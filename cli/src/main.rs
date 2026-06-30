use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use futures::StreamExt;
use mnemos_core::{App, AppConfig};
use std::io::{BufRead, Write};
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "mnemos", version, about = "Mnemos — AI life & code partner with persistent memory")]
struct Cli {
    #[arg(short, long, global = true)]
    config: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Interactive REPL chat
    Chat {
        #[arg(short, long, default_value = "default")]
        session: String,
        /// Disable streaming output and print the full response at the end.
        #[arg(long)]
        no_stream: bool,
    },
    /// One-shot prompt (non-interactive)
    Ask {
        #[arg(short, long, default_value = "default")]
        session: String,
        prompt: String,
        #[arg(long)]
        no_stream: bool,
    },
    /// Inspect memory
    Memory {
        #[command(subcommand)]
        op: MemoryOp,
    },
    /// Manage skills
    Skills {
        #[command(subcommand)]
        op: SkillsOp,
    },
    /// Sessions
    Sessions {
        #[command(subcommand)]
        op: SessionOp,
    },
    /// MCP server (stdio JSON-RPC) — lets external agents read/write Mnemos memory.
    /// Omitting the subcommand defaults to `serve` for compatibility with external launchers.
    Mcp {
        #[command(subcommand)]
        op: Option<MnemosOp>,
    },
    /// Write a default config file at the standard location.
    /// Also seeds identity from SOUL.md / USER.md in the current working dir if present.
    Init {
        /// Override identity name (default: mnemos)
        #[arg(long)]
        identity: Option<String>,
    },
    /// Run a single consolidation pass (Hot → Warm)
    Consolidate,
    /// Run an autonomous loop: scheduled consolidation + second-brain watcher (Ctrl-C to stop)
    Daemon,
    /// Quick health check: config, providers, DB
    Doctor,
    /// Copy the Mnemos DB to a backup file
    Backup {
        /// Destination path (default: ~/.mnemos/backups/mnemos-YYYY-MM-DD.db)
        #[arg(short, long)]
        to: Option<PathBuf>,
    },
    /// Manage encryption keys
    Key {
        #[command(subcommand)]
        op: KeyOp,
    },
}

#[derive(Subcommand)]
enum MemoryOp {
    /// Recent Hot episodes for a session
    Recent {
        #[arg(short, long, default_value = "default")]
        session: String,
        #[arg(short, long, default_value_t = 20)]
        limit: i64,
    },
    /// All Warm facts
    Facts,
    /// Cold core memories
    Core,
    /// Search facts + core memories by keywords
    Search { query: String },
    /// Add a Cold core memory
    Remember {
        #[arg(short, long, default_value = "general")]
        category: String,
        #[arg(short, long, default_value_t = 0.7)]
        importance: f32,
        content: String,
    },
    /// Forget a Warm fact or Cold core memory by id
    Forget { id: String },
}

#[derive(Subcommand)]
enum SkillsOp {
    /// List installed skills
    List,
    /// Search the registry
    Search { query: String },
    /// Install a skill by id
    Install { id: String },
    /// Uninstall a skill by id
    Uninstall { id: String },
    /// Sync registry index from upstream
    Sync,
    /// Activate a skill for the given session
    Use {
        #[arg(short, long, default_value = "default")]
        session: String,
        id: String,
    },
    /// Deactivate a skill from a session
    Drop {
        #[arg(short, long, default_value = "default")]
        session: String,
        id: String,
    },
    /// Show active skills for a session
    Active {
        #[arg(short, long, default_value = "default")]
        session: String,
    },
}

#[derive(Subcommand)]
enum SessionOp {
    /// List all sessions
    List,
    /// Create or rename a session
    Set {
        id: String,
        #[arg(short, long)]
        label: Option<String>,
    },
    /// Delete a session (episodes + skill activations)
    Delete { id: String },
}

#[derive(Subcommand)]
enum MnemosOp {
    /// Start the MCP server on stdio
    Serve,
}

#[derive(Subcommand)]
enum KeyOp {
    /// Generate a new random 32-byte encryption key (64 hex chars).
    /// Add the output to ~/.mnemos/config.yaml under mnemos.encryption_key,
    /// or export it as MNEMOS_KEY in your shell environment.
    Generate,
}

#[tokio::main]
async fn main() -> Result<()> {
    let _log_guard = init_logging();

    let cli = Cli::parse();
    let config = AppConfig::load_or_default(cli.config.as_deref())
        .context("load config")?;

    match cli.cmd.unwrap_or(Cmd::Chat {
        session: "default".into(),
        no_stream: false,
    }) {
        Cmd::Init { identity } => {
            let mut cfg = AppConfig::default();
            if let Some(id) = identity {
                cfg.identity = id;
            }
            let path = cfg.save(cli.config.as_deref())?;
            println!("wrote default config to {}", path.display());
            // Seed identity from local SOUL.md / USER.md if present.
            let app = App::boot(cfg).await?;
            let soul = PathBuf::from("SOUL.md");
            let user = PathBuf::from("USER.md");
            app.bootstrap_identity(Some(&soul), Some(&user)).await?;
            println!(
                "initialised memory at {}",
                app.config.mnemos.data_dir.display()
            );
            if soul.exists() {
                println!("seeded identity from SOUL.md");
            }
            if user.exists() {
                println!("seeded user profile from USER.md");
            }
        }
        Cmd::Chat { session, no_stream } => {
            let app = App::boot(config).await?;
            // ensure the session exists in the SessionStore
            app.store.sessions().upsert(&session, None).await.ok();
            println!("mnemos — session: {} (Ctrl-D to exit)", session);
            let stdin = std::io::stdin();
            let mut stdout = std::io::stdout();
            loop {
                print!("> ");
                stdout.flush().ok();
                let mut line = String::new();
                let read = stdin.lock().read_line(&mut line)?;
                if read == 0 {
                    println!();
                    break;
                }
                let input = line.trim();
                if input.is_empty() {
                    continue;
                }
                if no_stream {
                    match app.chat(&session, input).await {
                        Ok(t) => println!("\n{}\n", t.text),
                        Err(e) => eprintln!("error: {e}"),
                    }
                } else {
                    match stream_to_stdout(&app, &session, input).await {
                        Ok(()) => {}
                        Err(e) => eprintln!("error: {e}"),
                    }
                }
            }
        }
        Cmd::Ask {
            session,
            prompt,
            no_stream,
        } => {
            let app = App::boot(config).await?;
            if no_stream {
                let t = app.chat(&session, &prompt).await?;
                println!("{}", t.text);
            } else {
                stream_to_stdout(&app, &session, &prompt).await?;
            }
        }
        Cmd::Memory { op } => {
            // Abrir con embedder (si está configurado) para que `remember` embeba y
            // `search` pueda hacer búsqueda semántica. Sin embedder → solo keyword.
            let embedder = mnemos_core::build_embedder(&config.embedder);
            let store =
                mnemos::Mnemos::open_with_embedder(config.mnemos.clone(), embedder).await?;
            match op {
                MemoryOp::Recent { session, limit } => {
                    for ep in store.hot().recent(&session, limit).await? {
                        println!(
                            "[{}] {} {}",
                            ep.created_at.format("%Y-%m-%d %H:%M:%S"),
                            ep.role.as_str(),
                            ep.content.lines().next().unwrap_or("")
                        );
                    }
                }
                MemoryOp::Facts => {
                    for f in store.warm().all().await? {
                        println!("{}\t{}\t{}", f.subject, f.predicate, f.object);
                    }
                }
                MemoryOp::Core => {
                    for c in store.cold().list_core(None).await? {
                        println!(
                            "[{}] {} (importance={:.2})",
                            c.category, c.content, c.importance
                        );
                    }
                }
                MemoryOp::Search { query } => {
                    // Híbrido RRF (semántica + keyword). Sin embedder degrada a keyword-solo.
                    let mode = if store.semantic_search_available() {
                        "híbrido: semántica + keyword"
                    } else {
                        "keyword (sin embedder configurado)"
                    };
                    println!("# facts ({mode})");
                    for h in store.hybrid_search_facts(&query, 10).await? {
                        println!("{:.4}\t{}", h.score, h.text);
                    }
                    println!("# core ({mode})");
                    for h in store.hybrid_search_core(&query, 10).await? {
                        println!("{:.4}\t{}", h.score, h.text);
                    }
                }
                MemoryOp::Remember {
                    category,
                    importance,
                    content,
                } => {
                    let cm = store
                        .put_core(&category, &content, importance.clamp(0.0, 1.0))
                        .await?;
                    println!("remembered {} ({})", cm.id, cm.category);
                }
                MemoryOp::Forget { id } => {
                    store.warm().delete(&id).await?;
                    store.cold().delete_core(&id).await?;
                    println!("forgot {id}");
                }
            }
        }
        Cmd::Consolidate => {
            let app = App::boot(config).await?;
            app.consolidate_once().await?;
            println!("consolidation complete");
        }
        Cmd::Daemon => {
            let app = App::boot(config).await?;
            let _consol = app.spawn_consolidator();
            let _sb = app.spawn_second_brain().await?;
            println!(
                "mnemos daemon running (consolidator + second-brain) — Ctrl-C to stop"
            );
            tokio::signal::ctrl_c().await?;
            println!("\nshutting down");
        }
        Cmd::Sessions { op } => {
            let store = mnemos::Mnemos::open(config.mnemos.clone()).await?;
            match op {
                SessionOp::List => {
                    for s in store.sessions().list().await? {
                        let label = s.label.unwrap_or_default();
                        println!("{}\t{}\t{}", s.id, label, s.started_at);
                    }
                }
                SessionOp::Set { id, label } => {
                    let s = store.sessions().upsert(&id, label.as_deref()).await?;
                    println!("session set: {} ({})", s.id, s.label.unwrap_or_default());
                }
                SessionOp::Delete { id } => {
                    store.sessions().delete(&id).await?;
                    println!("deleted session {id}");
                }
            }
        }
        Cmd::Skills { op } => {
            let (cache, install) = skills::RegistryClient::default_paths();
            let url = config
                .skills_registry
                .clone()
                .unwrap_or_else(|| "https://github.com/mnemos/skills-registry".into());
            let client = skills::RegistryClient::new(url, cache, install);
            match op {
                SkillsOp::Sync => {
                    client.fetch_or_clone()?;
                    println!("registry synced");
                }
                SkillsOp::List => {
                    for s in client.installed_skills()? {
                        println!(
                            "{}\tv{}\t{}",
                            s.manifest.id,
                            s.manifest.version,
                            s.manifest.description.unwrap_or_default()
                        );
                    }
                }
                SkillsOp::Search { query } => {
                    for e in client.search(&query)? {
                        println!(
                            "{}\t{}\t{}",
                            e.id,
                            e.version,
                            e.description.unwrap_or_default()
                        );
                    }
                }
                SkillsOp::Install { id } => {
                    let p = client.install(&id)?;
                    println!("installed at {}", p.display());
                }
                SkillsOp::Uninstall { id } => {
                    client.uninstall(&id)?;
                    println!("uninstalled {id}");
                }
                SkillsOp::Use { session, id } => {
                    if !client.is_installed(&id) {
                        anyhow::bail!("skill {id} is not installed (run `mnemos skills install {id}`)");
                    }
                    let store = mnemos::Mnemos::open(config.mnemos.clone()).await?;
                    store.sessions().upsert(&session, None).await?;
                    store.sessions().activate_skill(&session, &id).await?;
                    println!("activated {id} for session {session}");
                }
                SkillsOp::Drop { session, id } => {
                    let store = mnemos::Mnemos::open(config.mnemos.clone()).await?;
                    store.sessions().deactivate_skill(&session, &id).await?;
                    println!("dropped {id} from session {session}");
                }
                SkillsOp::Active { session } => {
                    let store = mnemos::Mnemos::open(config.mnemos.clone()).await?;
                    for a in store.sessions().active_skills(&session).await? {
                        println!("{}\t{}", a.skill_id, a.activated_at);
                    }
                }
            }
        }
        Cmd::Mcp { op } => match op.unwrap_or(MnemosOp::Serve) {
            MnemosOp::Serve => {
                let embedder = mnemos_core::build_embedder(&config.embedder);
                let store =
                    mnemos::Mnemos::open_with_embedder(config.mnemos.clone(), embedder).await?;
                mnemos_core::mcp_server::serve_stdio(store).await?;
            }
        },
        Cmd::Doctor => doctor(&config).await?,
        Cmd::Backup { to } => backup(&config, to).await?,
        Cmd::Key { op } => match op {
            KeyOp::Generate => {
                let key = mnemos::Cipher::generate_key();
                println!("{key}");
                eprintln!("# Add to ~/.mnemos/config.yaml:");
                eprintln!("# mnemos:");
                eprintln!("#   encryption_key: \"{key}\"");
                eprintln!("# Or export in your shell: export MNEMOS_KEY={key}");
            }
        },
    }
    Ok(())
}

async fn doctor(config: &AppConfig) -> Result<()> {
    use std::env;
    println!("# Mnemos doctor");
    println!("config:        {}", AppConfig::default_path().display());
    println!("data dir:      {}", config.mnemos.data_dir.display());
    println!("sqlite path:   {}", config.mnemos.sqlite_path().display());
    println!("identity:      {}", config.identity);

    // Provider readiness
    let mut any_ready = false;
    if let Some(d) = &config.llm.default {
        println!("default model: {d}");
    } else {
        println!("default model: (none — chat will fail until configured)");
    }
    for (name, prov) in &config.llm.providers {
        let key_status = if prov.api_key.is_some() {
            "(literal key)".to_string()
        } else if let Some(env) = &prov.api_key_env {
            if env::var(env).is_ok() {
                any_ready = true;
                format!("env {env} ✓")
            } else {
                format!("env {env} (MISSING)")
            }
        } else {
            "(no key)".to_string()
        };
        println!("provider {:<14} {}", name, key_status);
    }
    if !any_ready {
        println!("warning: no provider has an API key resolved");
    }

    // Encryption status
    let enc_key = std::env::var("MNEMOS_KEY")
        .ok()
        .or_else(|| config.mnemos.encryption_key.clone());
    println!(
        "encryption:    {}",
        if enc_key.is_some() { "enabled (XChaCha20-Poly1305)" } else { "disabled" }
    );

    // DB open + counts
    match mnemos::Mnemos::open(config.mnemos.clone()).await {
        Ok(store) => {
            let facts = store.warm().all().await.map(|v| v.len()).unwrap_or(0);
            let core = store.cold().list_core(None).await.map(|v| v.len()).unwrap_or(0);
            let sessions = store.sessions().list().await.map(|v| v.len()).unwrap_or(0);
            println!("DB:            ok ({sessions} sessions, {facts} facts, {core} core memories)");
        }
        Err(e) => println!("DB:            FAILED — {e}"),
    }

    // Skills install dir
    let (cache, install) = skills::RegistryClient::default_paths();
    println!("skills cache:  {}", cache.display());
    println!("skills install:{}", install.display());

    // Second-brain roots
    if config.second_brain_roots.is_empty() {
        println!("second-brain:  (no roots configured)");
    } else {
        for r in &config.second_brain_roots {
            println!(
                "second-brain:  {} {}",
                if r.exists() { "✓" } else { "MISSING" },
                r.display()
            );
        }
    }
    Ok(())
}

async fn backup(config: &AppConfig, to: Option<PathBuf>) -> Result<()> {
    let src = config.mnemos.sqlite_path();
    if !src.exists() {
        anyhow::bail!("source db not found: {}", src.display());
    }
    let dst = to.unwrap_or_else(|| {
        let date = chrono_now_date();
        let dir = dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".mnemos")
            .join("backups");
        std::fs::create_dir_all(&dir).ok();
        dir.join(format!("mnemos-{date}.db"))
    });
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent).ok();
    }
    std::fs::copy(&src, &dst)
        .with_context(|| format!("copy {} -> {}", src.display(), dst.display()))?;
    println!("backed up to {}", dst.display());
    Ok(())
}

fn chrono_now_date() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = secs / 86_400;
    let mut y = 1970i64;
    let mut d = days as i64;
    loop {
        let leap = (y % 4 == 0 && y % 100 != 0) || (y % 400 == 0);
        let year_days = if leap { 366 } else { 365 };
        if d < year_days {
            break;
        }
        d -= year_days;
        y += 1;
    }
    let leap = (y % 4 == 0 && y % 100 != 0) || (y % 400 == 0);
    let months = if leap {
        [31, 29, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31]
    } else {
        [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31]
    };
    let mut m = 0usize;
    while m < 12 && d >= months[m] {
        d -= months[m];
        m += 1;
    }
    format!("{:04}-{:02}-{:02}", y, m + 1, d + 1)
}

/// Initialize logging: stderr (human) + rotating file at `~/.mnemos/logs/mnemos.log`.
fn init_logging() -> Option<tracing_appender::non_blocking::WorkerGuard> {
    use tracing_subscriber::layer::SubscriberExt;
    use tracing_subscriber::util::SubscriberInitExt;
    use tracing_subscriber::EnvFilter;

    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let stderr_layer = tracing_subscriber::fmt::layer()
        .with_writer(std::io::stderr)
        .with_target(false);

    let log_dir = dirs::home_dir()
        .map(|h| h.join(".mnemos").join("logs"))
        .unwrap_or_else(|| std::path::PathBuf::from("./mnemos-logs"));
    if std::fs::create_dir_all(&log_dir).is_ok() {
        let appender = tracing_appender::rolling::daily(&log_dir, "mnemos.log");
        let (nb, guard) = tracing_appender::non_blocking(appender);
        let file_layer = tracing_subscriber::fmt::layer()
            .with_writer(nb)
            .with_ansi(false)
            .with_target(false);
        tracing_subscriber::registry()
            .with(filter)
            .with(stderr_layer)
            .with(file_layer)
            .init();
        return Some(guard);
    }
    tracing_subscriber::registry()
        .with(filter)
        .with(stderr_layer)
        .init();
    None
}

async fn stream_to_stdout(app: &App, session: &str, prompt: &str) -> Result<()> {
    use agent_core::AgentStreamEvent;
    let mut s = app.agent.chat_stream(session, prompt).await?;
    let mut stdout = std::io::stdout();
    while let Some(ev) = s.next().await {
        match ev {
            AgentStreamEvent::Text(t) => {
                stdout.write_all(t.as_bytes())?;
                stdout.flush()?;
            }
            AgentStreamEvent::ToolCallStart { server, tool, .. } => {
                eprintln!("\n  [tool {server}::{tool}…]");
            }
            AgentStreamEvent::ToolCallEnd { server, tool, is_error, .. } => {
                if is_error {
                    eprintln!("  [tool {server}::{tool} error]");
                } else {
                    eprintln!("  [tool {server}::{tool} ok]");
                }
            }
            AgentStreamEvent::Done { .. } => {
                println!();
            }
            AgentStreamEvent::Error(e) => {
                eprintln!("\nerror: {e}");
                break;
            }
        }
    }
    Ok(())
}
