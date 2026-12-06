//! Outbound webhook notifications fired after each consolidation cycle.
//!
//! Configure in `~/.mnemos/config.yaml`:
//! ```yaml
//! webhooks:
//!   - url: "https://hooks.slack.com/services/..."
//!     events: ["consolidation_done"]
//!   - url: "https://ntfy.sh/my-topic"
//!     secret: "mysecret"          # optional HMAC-SHA256 signing
//!     events: ["core_promoted"]
//!     headers:
//!       Title: "Mnemos memory update"
//! ```
//!
//! Every matched webhook receives a POST with `Content-Type: application/json`
//! and, when `secret` is set, an `X-Mnemos-Signature: sha256=<hex>` header
//! (HMAC-SHA256 of the raw body — same convention as GitHub webhooks).
//!
//! Delivery is fire-and-forget; failures are logged as warnings.

use crate::config::WebhookConfig;
use hmac::{Hmac, Mac};
use mnemos::consolidator::ConsolidationReport;
use serde_json::{json, Value};
use sha2::Sha256;

type HmacSha256 = Hmac<Sha256>;

// ── public API ────────────────────────────────────────────────────────────────

/// Fire all webhooks whose `events` list matches `consolidation_done` or
/// `core_promoted`. Each delivery is spawned as a background tokio task;
/// the caller does not wait for HTTP responses.
pub async fn fire_all(webhooks: &[WebhookConfig], report: &ConsolidationReport) {
    if webhooks.is_empty() {
        return;
    }

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .unwrap_or_default();

    let now = chrono::Utc::now().to_rfc3339();

    // consolidation_done — fired whenever there was any activity
    if report.facts_created > 0 || report.cores_promoted > 0 || report.episodes_processed > 0 {
        let payload = json!({
            "event": "consolidation_done",
            "timestamp": now,
            "data": {
                "episodes_processed": report.episodes_processed,
                "facts_created": report.facts_created,
                "cores_promoted": report.cores_promoted,
                "episodes_archived": report.episodes_archived,
                "facts_superseded": report.facts_superseded,
            }
        });
        for cfg in webhooks {
            if cfg.wants("consolidation_done") {
                spawn_deliver(client.clone(), cfg.clone(), payload.clone());
            }
        }
    }

    // core_promoted — fired once per cycle when at least one cold memory was promoted
    if report.cores_promoted > 0 {
        let payload = json!({
            "event": "core_promoted",
            "timestamp": now,
            "data": {
                "count": report.cores_promoted,
                "facts_source": report.facts_created,
            }
        });
        for cfg in webhooks {
            if cfg.wants("core_promoted") {
                spawn_deliver(client.clone(), cfg.clone(), payload.clone());
            }
        }
    }
}

// ── internals ─────────────────────────────────────────────────────────────────

fn spawn_deliver(client: reqwest::Client, cfg: WebhookConfig, payload: Value) {
    tokio::spawn(async move {
        if let Err(e) = deliver(&client, &cfg, &payload).await {
            tracing::warn!(url = %cfg.url, error = %e, "webhook delivery failed");
        } else {
            tracing::debug!(url = %cfg.url, event = %payload["event"], "webhook delivered");
        }
    });
}

async fn deliver(
    client: &reqwest::Client,
    cfg: &WebhookConfig,
    payload: &Value,
) -> anyhow::Result<()> {
    let body = serde_json::to_vec(payload)?;

    let mut req = client
        .post(&cfg.url)
        .header("Content-Type", "application/json")
        .header("User-Agent", "mnemos-webhook/0.1");

    // HMAC-SHA256 signing: X-Mnemos-Signature: sha256=<hex>
    if let Some(secret) = &cfg.secret {
        let mut mac = HmacSha256::new_from_slice(secret.as_bytes())
            .map_err(|e| anyhow::anyhow!("HMAC init: {e}"))?;
        mac.update(&body);
        let sig = hex::encode(mac.finalize().into_bytes());
        req = req.header("X-Mnemos-Signature", format!("sha256={sig}"));
    }

    // Custom headers from config
    for (k, v) in &cfg.headers {
        req = req.header(k.as_str(), v.as_str());
    }

    let resp = req.body(body).send().await?;
    let status = resp.status();
    if !status.is_success() {
        anyhow::bail!("HTTP {status}");
    }
    Ok(())
}
