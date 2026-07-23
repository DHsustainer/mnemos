import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";

type Cfg = any;

export default function SettingsPane({ disabled }: { disabled: boolean }) {
  const [cfg, setCfg] = useState<Cfg | null>(null);
  const [raw, setRaw] = useState("");
  const [status, setStatus] = useState<string | null>(null);
  const [mode, setMode] = useState<"form" | "json">("form");

  async function load() {
    try {
      const c = await invoke<Cfg>("get_config");
      setCfg(c);
      setRaw(JSON.stringify(c, null, 2));
    } catch (e) {
      setStatus(String(e));
    }
  }

  useEffect(() => {
    if (!disabled) load();
  }, [disabled]);

  async function save() {
    setStatus(null);
    let body: Cfg;
    if (mode === "json") {
      try {
        body = JSON.parse(raw);
      } catch (e) {
        setStatus(`JSON parse error: ${e}`);
        return;
      }
    } else {
      body = cfg;
    }
    try {
      await invoke("save_config", { config: body });
      setStatus("saved");
      load();
    } catch (e) {
      setStatus(`save failed: ${e}`);
    }
  }

  function updateProvider(name: string, field: string, value: string) {
    if (!cfg) return;
    const providers = { ...(cfg.llm?.providers || {}) };
    providers[name] = { ...providers[name], [field]: value };
    setCfg({ ...cfg, llm: { ...cfg.llm, providers } });
  }

  function addProvider(name: string) {
    if (!cfg) return;
    const providers = { ...(cfg.llm?.providers || {}) };
    if (providers[name]) return;
    providers[name] = { api_key_env: `${name.toUpperCase()}_API_KEY` };
    setCfg({ ...cfg, llm: { ...cfg.llm, providers } });
  }

  function removeProvider(name: string) {
    if (!cfg) return;
    const providers = { ...(cfg.llm?.providers || {}) };
    delete providers[name];
    setCfg({ ...cfg, llm: { ...cfg.llm, providers } });
  }

  if (!cfg) {
    return (
      <div className="h-full flex items-center justify-center text-muted">
        loading config…
      </div>
    );
  }

  return (
    <div className="h-full overflow-auto p-6 space-y-6">
      <header className="flex items-center justify-between">
        <h1 className="text-lg">Settings</h1>
        <div className="flex gap-2 items-center">
          <button
            onClick={() => setMode(mode === "form" ? "json" : "form")}
            className="text-xs px-2 py-1 rounded border border-border"
          >
            {mode === "form" ? "JSON" : "form"}
          </button>
          <button
            onClick={save}
            className="text-xs px-3 py-1 rounded bg-accent text-bg"
          >
            save &amp; reboot
          </button>
        </div>
      </header>
      {status && (
        <div className="text-xs text-muted border border-border rounded px-2 py-1 bg-panel">
          {status}
        </div>
      )}

      {mode === "json" ? (
        <textarea
          value={raw}
          onChange={(e) => setRaw(e.target.value)}
          className="w-full h-[60vh] bg-panel border border-border rounded p-3 text-xs font-mono"
        />
      ) : (
        <>
          <section className="space-y-3">
            <h2 className="text-sm font-medium">Identity</h2>
            <div className="grid grid-cols-2 gap-2 max-w-xl">
              <label className="text-xs text-muted">identity name</label>
              <input
                value={cfg.identity || ""}
                onChange={(e) => setCfg({ ...cfg, identity: e.target.value })}
                className="bg-panel border border-border rounded px-2 py-1 text-sm"
              />
            </div>
          </section>

          <section className="space-y-3">
            <h2 className="text-sm font-medium">LLM router</h2>
            <div className="grid grid-cols-2 gap-2 max-w-xl items-center">
              <label className="text-xs text-muted">default model</label>
              <input
                value={cfg.llm?.default || ""}
                onChange={(e) =>
                  setCfg({
                    ...cfg,
                    llm: { ...cfg.llm, default: e.target.value },
                  })
                }
                placeholder="anthropic/claude-opus-4-7"
                className="bg-panel border border-border rounded px-2 py-1 text-sm"
              />
              <label className="text-xs text-muted">fallback model</label>
              <input
                value={cfg.llm?.fallback || ""}
                onChange={(e) =>
                  setCfg({
                    ...cfg,
                    llm: { ...cfg.llm, fallback: e.target.value },
                  })
                }
                placeholder="openai/gpt-4o"
                className="bg-panel border border-border rounded px-2 py-1 text-sm"
              />
            </div>

            <div className="space-y-2">
              {Object.entries(cfg.llm?.providers || {}).map(
                ([name, prov]: [string, any]) => (
                  <div
                    key={name}
                    className="border border-border bg-panel rounded p-3 space-y-1"
                  >
                    <div className="flex justify-between items-center">
                      <div className="font-medium text-sm">{name}</div>
                      <button
                        onClick={() => removeProvider(name)}
                        className="text-xs text-muted hover:text-red-400"
                      >
                        remove
                      </button>
                    </div>
                    <div className="grid grid-cols-3 gap-2 text-xs items-center">
                      <span className="text-muted">API key env</span>
                      <input
                        value={prov.api_key_env || ""}
                        onChange={(e) =>
                          updateProvider(name, "api_key_env", e.target.value)
                        }
                        className="col-span-2 bg-bg border border-border rounded px-2 py-1"
                      />
                      <span className="text-muted">API key (literal)</span>
                      <input
                        value={prov.api_key || ""}
                        onChange={(e) =>
                          updateProvider(name, "api_key", e.target.value)
                        }
                        type="password"
                        className="col-span-2 bg-bg border border-border rounded px-2 py-1"
                      />
                      <span className="text-muted">base URL</span>
                      <input
                        value={prov.base_url || ""}
                        onChange={(e) =>
                          updateProvider(name, "base_url", e.target.value)
                        }
                        className="col-span-2 bg-bg border border-border rounded px-2 py-1"
                      />
                    </div>
                  </div>
                )
              )}
              <div className="flex gap-2">
                {["anthropic", "openai", "google", "ollama", "openai-compat"].map(
                  (p) => (
                    <button
                      key={p}
                      onClick={() => addProvider(p)}
                      className="text-xs px-2 py-1 rounded border border-border text-muted hover:text-accent"
                    >
                      + {p}
                    </button>
                  )
                )}
              </div>
            </div>
          </section>

          <section className="space-y-2">
            <h2 className="text-sm font-medium">Embeddings (semantic search)</h2>
            <div className="text-xs text-muted">
              Local ONNX model, multilingual (ES ↔ EN), no API key. Without it,
              search degrades to keyword-only. HTTP embedders are configurable
              in JSON mode.
            </div>
            <div className="flex gap-2">
              {(["none", "fastembed"] as const).map((k) => (
                <button
                  key={k}
                  onClick={() => setCfg({ ...cfg, embedder: { kind: k } })}
                  className={`text-xs px-3 py-1 rounded border ${
                    (cfg.embedder?.kind || "none") === k
                      ? "border-accent text-accent"
                      : "border-border text-muted hover:text-accent"
                  }`}
                >
                  {k === "none" ? "off (keyword-only)" : "fastembed (local ONNX)"}
                </button>
              ))}
            </div>
          </section>

          <section className="space-y-3">
            <h2 className="text-sm font-medium">Second brain roots</h2>
            <div className="text-xs text-muted">
              Folders Mnemos watches and indexes into Warm memory.
            </div>
            {(cfg.second_brain_roots || []).map((p: string, i: number) => (
              <div key={i} className="flex gap-2 items-center">
                <input
                  value={p}
                  onChange={(e) => {
                    const next = [...(cfg.second_brain_roots || [])];
                    next[i] = e.target.value;
                    setCfg({ ...cfg, second_brain_roots: next });
                  }}
                  className="flex-1 bg-panel border border-border rounded px-2 py-1 text-sm"
                />
                <button
                  onClick={() => {
                    const next = (cfg.second_brain_roots || []).filter(
                      (_: any, j: number) => j !== i
                    );
                    setCfg({ ...cfg, second_brain_roots: next });
                  }}
                  className="text-xs text-muted hover:text-red-400"
                >
                  remove
                </button>
              </div>
            ))}
            <button
              onClick={() =>
                setCfg({
                  ...cfg,
                  second_brain_roots: [...(cfg.second_brain_roots || []), ""],
                })
              }
              className="text-xs px-2 py-1 rounded border border-border"
            >
              + add path
            </button>
          </section>

          <section className="space-y-2">
            <h2 className="text-sm font-medium">Skills registry</h2>
            <input
              value={cfg.skills_registry || ""}
              onChange={(e) =>
                setCfg({ ...cfg, skills_registry: e.target.value })
              }
              className="w-full max-w-xl bg-panel border border-border rounded px-2 py-1 text-sm"
              placeholder="https://github.com/mnemos/skills-registry"
            />
          </section>
        </>
      )}
    </div>
  );
}
