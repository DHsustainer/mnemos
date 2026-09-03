import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Download, RefreshCw, RotateCw, Sparkles, Store, Trash2 } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { PAGE_INSET_X, PaneHeader } from "@/components/ui/layout";
import { SearchField } from "@/components/ui/search-field";
import { SegmentedControl } from "@/components/ui/segmented-control";
import { Separator } from "@/components/ui/separator";
import { EmptyState, ErrorState, Loader, LoaderPanel } from "@/components/ui/states";
import { Switch } from "@/components/ui/switch";
import { friendlyError } from "@/lib/errors";

/*
  Skills: instrucciones (SKILL.md) que el agente puede activar por sesión.
  Dos vistas: lo instalado, con su interruptor por sesión; y el marketplace
  (registro remoto), para traer más.
*/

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

type View = "installed" | "market";

function trustVariant(trust?: string): "success" | "warning" | "neutral" {
  if (!trust) return "neutral";
  if (/verified|official|trusted/i.test(trust)) return "success";
  if (/untrusted|unknown/i.test(trust)) return "warning";
  return "neutral";
}

export default function SkillsPane({
  session,
  disabled,
}: {
  session: string;
  disabled: boolean;
}) {
  const [view, setView] = useState<View>("installed");
  const [installed, setInstalled] = useState<InstalledSkill[]>([]);
  const [registry, setRegistry] = useState<RegistryEntry[] | null>(null);
  const [active, setActive] = useState<ActiveSkill[]>([]);
  const [query, setQuery] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [searching, setSearching] = useState(false);

  async function refresh() {
    setError(null);
    try {
      setInstalled(await invoke<InstalledSkill[]>("skills_installed"));
      setActive(await invoke<ActiveSkill[]>("skills_active", { session }));
    } catch (e) {
      setError(friendlyError(e));
    } finally {
      setLoading(false);
    }
  }

  useEffect(() => {
    if (!disabled) refresh();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [session, disabled]);

  async function run(id: string, label: string, fn: () => Promise<unknown>) {
    setBusy(id);
    setError(null);
    setNote(null);
    try {
      await fn();
      setNote(label);
      await refresh();
    } catch (e) {
      setError(friendlyError(e));
    } finally {
      setBusy(null);
    }
  }

  async function search() {
    setSearching(true);
    setError(null);
    try {
      setRegistry(await invoke<RegistryEntry[]>("skills_search", { query }));
    } catch (e) {
      setError(friendlyError(e));
    } finally {
      setSearching(false);
    }
  }

  async function sync() {
    await run("__sync", "Registro sincronizado", () => invoke("skills_sync"));
    search();
  }

  const isActive = (id: string) => active.some((a) => a.skill_id === id);
  const activeCount = installed.filter((s) => isActive(s.id)).length;

  return (
    <div className="flex h-full flex-col">
      <PaneHeader title="Skills" subtitle={`${activeCount} activas en «${session}»`}>
        <SegmentedControl
          value={view}
          onChange={setView}
          size="sm"
          options={[
            { value: "installed", label: `Instaladas (${installed.length})` },
            { value: "market", label: "Marketplace" },
          ]}
        />
        <div className="ml-auto flex items-center gap-2">
          {view === "market" && (
            <>
              <SearchField
                value={query}
                onChange={setQuery}
                onEnter={search}
                placeholder="Buscar en el registro…"
                className="w-56"
              />
              <Button variant="secondary" size="sm" onClick={sync} disabled={busy !== null}>
                <RefreshCw />
                Sincronizar
              </Button>
            </>
          )}
          <Button variant="ghost" size="icon-sm" onClick={refresh} title="Recargar">
            <RotateCw size={14} />
          </Button>
        </div>
      </PaneHeader>

      <div className={`min-h-0 flex-1 overflow-y-auto py-5 ${PAGE_INSET_X}`}>
        <div className="mx-auto max-w-2xl space-y-4">
          {error && <ErrorState title="Skills" detail={error} />}
          {note && !error && <p className="text-xs text-success">{note}</p>}

          {view === "installed" &&
            (loading ? (
              <LoaderPanel label="Cargando skills" />
            ) : installed.length === 0 ? (
              <EmptyState
                icon={Sparkles}
                title="No hay skills instaladas"
                description="Sincroniza el marketplace y trae las que quieras. Una skill activa se inyecta en el contexto del agente de esta sesión."
                action={
                  <Button variant="secondary" size="sm" onClick={() => setView("market")}>
                    <Store />
                    Ir al marketplace
                  </Button>
                }
              />
            ) : (
              <div>
                {installed.map((s, i) => {
                  const on = isActive(s.id);
                  return (
                    <div key={s.id}>
                      {i > 0 && <Separator />}
                      <div className="flex items-start justify-between gap-4 py-3">
                        <div className="min-w-0 space-y-1">
                          <div className="flex flex-wrap items-center gap-2">
                            <span className="text-sm font-medium text-text">{s.id}</span>
                            <span className="font-mono text-[11px] text-text-dim">
                              v{s.version}
                            </span>
                            {s.trust && (
                              <Badge variant={trustVariant(s.trust)}>{s.trust}</Badge>
                            )}
                            {on && <Badge variant="warm">activa</Badge>}
                          </div>
                          {s.description && (
                            <p className="text-xs leading-relaxed text-text-dim">
                              {s.description}
                            </p>
                          )}
                          {s.tags && s.tags.length > 0 && (
                            <div className="flex flex-wrap gap-1">
                              {s.tags.map((t) => (
                                <Badge key={t} variant="outline">
                                  {t}
                                </Badge>
                              ))}
                            </div>
                          )}
                        </div>
                        <div className="flex shrink-0 items-center gap-2">
                          <label className="flex items-center gap-2 text-xs text-text-muted">
                            <Switch
                              checked={on}
                              disabled={disabled || busy === s.id}
                              onCheckedChange={(next) =>
                                run(
                                  s.id,
                                  next ? `${s.id} activada` : `${s.id} desactivada`,
                                  () =>
                                    invoke(next ? "skills_activate" : "skills_deactivate", {
                                      session,
                                      id: s.id,
                                    })
                                )
                              }
                              aria-label={`Usar ${s.id} en esta sesión`}
                            />
                            en sesión
                          </label>
                          <Button
                            variant="ghost"
                            size="icon-sm"
                            title="Desinstalar"
                            disabled={disabled || busy === s.id}
                            onClick={() =>
                              run(s.id, `${s.id} desinstalada`, () =>
                                invoke("skills_uninstall", { id: s.id })
                              )
                            }
                          >
                            <Trash2 />
                          </Button>
                        </div>
                      </div>
                    </div>
                  );
                })}
              </div>
            ))}

          {view === "market" &&
            (searching ? (
              <Loader label="Buscando" className="py-8" />
            ) : registry === null ? (
              <EmptyState
                icon={Store}
                title="Marketplace"
                description="Sincroniza el registro para ver qué hay, y filtra por nombre o etiqueta."
                action={
                  <Button size="sm" onClick={sync} disabled={busy !== null}>
                    <RefreshCw />
                    Sincronizar ahora
                  </Button>
                }
              />
            ) : registry.length === 0 ? (
              <EmptyState
                icon={Store}
                title="Sin resultados"
                description={query ? `Nada coincide con «${query}».` : "El registro está vacío."}
              />
            ) : (
              <div>
                {registry.map((s, i) => {
                  const inst = installed.some((x) => x.id === s.id);
                  return (
                    <div key={s.id}>
                      {i > 0 && <Separator />}
                      <div className="flex items-start justify-between gap-4 py-3">
                        <div className="min-w-0 space-y-1">
                          <div className="flex flex-wrap items-center gap-2">
                            <span className="text-sm font-medium text-text">{s.id}</span>
                            <span className="font-mono text-[11px] text-text-dim">
                              v{s.version}
                            </span>
                            {inst && <Badge variant="success">instalada</Badge>}
                          </div>
                          {s.description && (
                            <p className="text-xs leading-relaxed text-text-dim">
                              {s.description}
                            </p>
                          )}
                        </div>
                        {!inst && (
                          <Button
                            size="sm"
                            disabled={busy !== null}
                            onClick={() =>
                              run(s.id, `${s.id} instalada`, () =>
                                invoke("skills_install", { id: s.id })
                              )
                            }
                          >
                            <Download />
                            {busy === s.id ? "Instalando…" : "Instalar"}
                          </Button>
                        )}
                      </div>
                    </div>
                  );
                })}
              </div>
            ))}
        </div>
      </div>
    </div>
  );
}
