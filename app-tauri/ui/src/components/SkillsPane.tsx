import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { friendlyError } from "@/lib/errors";
import { Loader } from "@/components/ui/states";

type InstalledSkill = {
  id: string;
  version: string;
  description?: string;
  tags?: string[];
  trust?: string;
};

type RegistryEntry = {
  id: string;
  version: string;
  description?: string;
  tags?: string[];
  sha256?: string;
};

type ActiveSkill = {
  session_id: string;
  skill_id: string;
  activated_at: string;
};

export default function SkillsPane({
  session,
  disabled,
}: {
  session: string;
  disabled: boolean;
}) {
  const [installed, setInstalled] = useState<InstalledSkill[]>([]);
  const [registry, setRegistry] = useState<RegistryEntry[]>([]);
  const [active, setActive] = useState<ActiveSkill[]>([]);
  const [query, setQuery] = useState("");
  const [status, setStatus] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [loading, setLoading] = useState(true);

  async function refresh() {
    setStatus(null);
    try {
      setInstalled(await invoke<InstalledSkill[]>("skills_installed"));
      setActive(await invoke<ActiveSkill[]>("skills_active", { session }));
    } catch (e) {
      setStatus(friendlyError(e));
    } finally {
      setLoading(false);
    }
  }

  useEffect(() => {
    refresh();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [session]);

  async function sync() {
    setBusy(true);
    setStatus("syncing registry…");
    try {
      await invoke("skills_sync");
      setStatus("registry synced");
      doSearch();
    } catch (e) {
      setStatus(`sync failed: ${friendlyError(e)}`);
    } finally {
      setBusy(false);
    }
  }

  async function doSearch() {
    try {
      const hits = await invoke<RegistryEntry[]>("skills_search", { query });
      setRegistry(hits);
    } catch (e) {
      setStatus(`search failed: ${friendlyError(e)}`);
    }
  }

  async function install(id: string) {
    setBusy(true);
    setStatus(`installing ${id}…`);
    try {
      await invoke("skills_install", { id });
      setStatus(`installed ${id}`);
      refresh();
    } catch (e) {
      setStatus(`install failed: ${friendlyError(e)}`);
    } finally {
      setBusy(false);
    }
  }

  async function uninstall(id: string) {
    setBusy(true);
    try {
      await invoke("skills_uninstall", { id });
      setStatus(`uninstalled ${id}`);
      refresh();
    } catch (e) {
      setStatus(`uninstall failed: ${friendlyError(e)}`);
    } finally {
      setBusy(false);
    }
  }

  async function activate(id: string) {
    try {
      await invoke("skills_activate", { session, id });
      refresh();
    } catch (e) {
      setStatus(`activate failed: ${friendlyError(e)}`);
    }
  }

  async function deactivate(id: string) {
    try {
      await invoke("skills_deactivate", { session, id });
      refresh();
    } catch (e) {
      setStatus(`deactivate failed: ${friendlyError(e)}`);
    }
  }

  const isActive = (id: string) => active.some((a) => a.skill_id === id);

  return (
    <div className="h-full overflow-auto p-6 space-y-6">
      {status && (
        <div className="text-xs text-text-muted border border-border rounded px-2 py-1 bg-surface">
          {status}
        </div>
      )}

      <section>
        <header className="flex justify-between items-center mb-3">
          <h2 className="text-sm font-medium">
            Installed skills{" "}
            <span className="text-text-muted text-xs">({installed.length})</span>
          </h2>
          <button
            onClick={refresh}
            className="text-xs text-text-muted hover:text-cold"
          >
            refresh
          </button>
        </header>
        {loading ? (
          <Loader label="Cargando skills" />
        ) : (
          installed.length === 0 && (
            <div className="text-text-muted text-sm">
              none installed yet — search the registry below.
            </div>
          )
        )}
        <div className="space-y-2">
          {installed.map((s) => (
            <div
              key={s.id}
              className="border border-border bg-surface rounded p-3 text-sm flex justify-between items-start gap-3"
            >
              <div>
                <div className="font-medium">
                  {s.id}{" "}
                  <span className="text-text-muted text-xs">v{s.version}</span>{" "}
                  <span className="text-xs text-cold">{s.trust}</span>
                </div>
                {s.description && (
                  <div className="text-text-muted text-xs">{s.description}</div>
                )}
                {s.tags && s.tags.length > 0 && (
                  <div className="text-xs text-text-muted/70 mt-1">
                    {s.tags.map((t) => `#${t}`).join(" ")}
                  </div>
                )}
              </div>
              <div className="flex gap-2">
                {isActive(s.id) ? (
                  <button
                    onClick={() => deactivate(s.id)}
                    className="text-xs px-2 py-1 rounded bg-cold text-bg"
                    disabled={disabled}
                  >
                    active — drop
                  </button>
                ) : (
                  <button
                    onClick={() => activate(s.id)}
                    className="text-xs px-2 py-1 rounded border border-border hover:border-cold"
                    disabled={disabled}
                  >
                    use in session
                  </button>
                )}
                <button
                  onClick={() => uninstall(s.id)}
                  className="text-xs px-2 py-1 rounded border border-border text-text-muted hover:text-danger"
                  disabled={disabled || busy}
                >
                  uninstall
                </button>
              </div>
            </div>
          ))}
        </div>
      </section>

      <section>
        <header className="flex justify-between items-center mb-3 gap-2">
          <h2 className="text-sm font-medium">Marketplace</h2>
          <div className="flex gap-2 items-center">
            <input
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              onKeyDown={(e) => e.key === "Enter" && doSearch()}
              placeholder="search"
              className="bg-surface border border-border rounded px-2 py-1 text-sm"
            />
            <button
              onClick={doSearch}
              className="text-xs px-2 py-1 rounded bg-cold text-bg"
              disabled={busy}
            >
              search
            </button>
            <button
              onClick={sync}
              className="text-xs px-2 py-1 rounded border border-border"
              disabled={busy}
            >
              sync
            </button>
          </div>
        </header>
        {registry.length === 0 && (
          <div className="text-text-muted text-sm">
            click <em>sync</em> to fetch the registry, then search.
          </div>
        )}
        <div className="space-y-2">
          {registry.map((s) => {
            const inst = installed.some((i) => i.id === s.id);
            return (
              <div
                key={s.id}
                className="border border-border bg-surface rounded p-3 text-sm flex justify-between items-start gap-3"
              >
                <div>
                  <div className="font-medium">
                    {s.id}{" "}
                    <span className="text-text-muted text-xs">v{s.version}</span>
                  </div>
                  {s.description && (
                    <div className="text-text-muted text-xs">{s.description}</div>
                  )}
                </div>
                <div className="flex gap-2">
                  {inst ? (
                    <span className="text-xs text-text-muted">installed</span>
                  ) : (
                    <button
                      onClick={() => install(s.id)}
                      className="text-xs px-2 py-1 rounded bg-cold text-bg"
                      disabled={busy}
                    >
                      install
                    </button>
                  )}
                </div>
              </div>
            );
          })}
        </div>
      </section>
    </div>
  );
}
