import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { History, Pencil, Plus, Trash2 } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Field, PAGE_INSET_X, PaneHeader } from "@/components/ui/layout";
import { Separator } from "@/components/ui/separator";
import { EmptyState, ErrorState, LoaderPanel } from "@/components/ui/states";
import { friendlyError } from "@/lib/errors";

/*
  Sesiones: cada una es un hilo de conversación con su propia memoria Hot y sus
  skills activas. Cambiar de sesión cambia lo que el chat restaura y lo que
  Memoria enseña en HOT.
*/

type Session = {
  id: string;
  label?: string;
  started_at: string;
  ended_at?: string;
};

function fmtDate(iso?: string): string {
  if (!iso) return "—";
  const d = new Date(iso);
  return isNaN(d.getTime()) ? "—" : d.toLocaleString();
}

/** Borrar en dos pasos, sin `confirm()` nativo: el segundo click confirma y el
 *  estado armado caduca solo. */
function DeleteButton({
  onConfirm,
  disabled,
  label = "Eliminar",
}: {
  onConfirm: () => void;
  disabled?: boolean;
  label?: string;
}) {
  const [arming, setArming] = useState(false);
  useEffect(() => {
    if (!arming) return;
    const t = setTimeout(() => setArming(false), 2500);
    return () => clearTimeout(t);
  }, [arming]);
  return (
    <Button
      variant={arming ? "destructive" : "ghost"}
      size="sm"
      disabled={disabled}
      onClick={() => (arming ? onConfirm() : setArming(true))}
      title={arming ? "Click otra vez para confirmar" : label}
    >
      <Trash2 />
      {arming ? "¿Seguro?" : label}
    </Button>
  );
}

export default function SessionsPane({
  disabled,
  active,
  onSelect,
}: {
  disabled: boolean;
  active: string;
  onSelect: (id: string) => void;
}) {
  const [sessions, setSessions] = useState<Session[]>([]);
  // `loading` distingue "aún no respondió" de "cargado y vacío": sin eso el primer
  // render enseña el estado vacío durante un instante aunque haya sesiones.
  const [loading, setLoading] = useState(true);
  const [draft, setDraft] = useState({ id: "", label: "" });
  const [creating, setCreating] = useState(false);
  const [renaming, setRenaming] = useState<Session | null>(null);
  const [newLabel, setNewLabel] = useState("");
  const [error, setError] = useState<string | null>(null);

  async function refresh() {
    setError(null);
    try {
      setSessions(await invoke<Session[]>("sessions_list"));
    } catch (e) {
      setError(friendlyError(e));
    } finally {
      setLoading(false);
    }
  }

  useEffect(() => {
    if (!disabled) refresh();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [disabled]);

  const idOk = /^[\w.-]+$/.test(draft.id.trim());

  async function create() {
    const id = draft.id.trim();
    if (!idOk) return;
    setCreating(true);
    try {
      await invoke("session_upsert", { id, label: draft.label.trim() || null });
      setDraft({ id: "", label: "" });
      onSelect(id);
      refresh();
    } catch (e) {
      setError(friendlyError(e));
    } finally {
      setCreating(false);
    }
  }

  async function rename() {
    if (!renaming) return;
    try {
      await invoke("session_upsert", { id: renaming.id, label: newLabel.trim() || null });
      setRenaming(null);
      refresh();
    } catch (e) {
      setError(friendlyError(e));
    }
  }

  async function remove(id: string) {
    try {
      await invoke("session_delete", { id });
      refresh();
    } catch (e) {
      setError(friendlyError(e));
    }
  }

  return (
    <div className="flex h-full flex-col">
      <PaneHeader title="Sesiones" subtitle="Cada sesión es un hilo con su memoria reciente">
        <span className="text-xs text-text-dim">
          activa: <span className="font-mono text-text-muted">{active}</span>
        </span>
      </PaneHeader>

      <div className={`min-h-0 flex-1 overflow-y-auto py-5 ${PAGE_INSET_X}`}>
        <div className="mx-auto max-w-2xl space-y-6">
          <form
            className="flex flex-wrap items-end gap-3"
            onSubmit={(e) => {
              e.preventDefault();
              create();
            }}
          >
            <div className="min-w-40 flex-1">
              <Field label="Nueva sesión">
                <Input
                  value={draft.id}
                  onChange={(e) => setDraft({ ...draft, id: e.target.value })}
                  placeholder="trabajo, diario-2026-09…"
                  className="font-mono text-xs"
                  spellCheck={false}
                  aria-invalid={draft.id.length > 0 && !idOk}
                />
              </Field>
            </div>
            <div className="min-w-40 flex-1">
              <Field label="Etiqueta (opcional)">
                <Input
                  value={draft.label}
                  onChange={(e) => setDraft({ ...draft, label: e.target.value })}
                  placeholder="Qué es esta sesión"
                />
              </Field>
            </div>
            <Button type="submit" disabled={disabled || creating || !idOk}>
              <Plus />
              Crear
            </Button>
            {draft.id.length > 0 && !idOk && (
              <p className="w-full text-[11px] text-warning">
                Solo letras, números, punto, guion o guion bajo — sin espacios.
              </p>
            )}
          </form>

          {error && <ErrorState title="Sesiones" detail={error} />}

          {loading ? (
            <LoaderPanel label="Cargando sesiones" />
          ) : sessions.length === 0 ? (
            <EmptyState
              icon={History}
              title="Todavía no hay sesiones"
              description="Se crea una al escribir el primer mensaje en el chat, o aquí arriba con el nombre que quieras."
            />
          ) : (
            <div>
              {sessions.map((s, i) => {
                const isActive = s.id === active;
                return (
                  <div key={s.id}>
                    {i > 0 && <Separator />}
                    <div className="flex items-center justify-between gap-4 py-3">
                      <div className="min-w-0 space-y-0.5">
                        <div className="flex items-center gap-2">
                          <span className="truncate font-mono text-sm text-text">
                            {s.id}
                          </span>
                          {isActive && <Badge variant="warm">activa</Badge>}
                        </div>
                        <div className="truncate text-xs text-text-dim">
                          {s.label ? `${s.label} · ` : ""}
                          desde {fmtDate(s.started_at)}
                        </div>
                      </div>
                      <div className="flex shrink-0 items-center gap-1">
                        {!isActive && (
                          <Button variant="secondary" size="sm" onClick={() => onSelect(s.id)}>
                            Usar
                          </Button>
                        )}
                        <Button
                          variant="ghost"
                          size="sm"
                          onClick={() => {
                            setRenaming(s);
                            setNewLabel(s.label ?? "");
                          }}
                        >
                          <Pencil />
                          Etiqueta
                        </Button>
                        <DeleteButton
                          disabled={isActive}
                          label={isActive ? "Activa" : "Eliminar"}
                          onConfirm={() => remove(s.id)}
                        />
                      </div>
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </div>
      </div>

      <Dialog open={renaming !== null} onOpenChange={(o) => !o && setRenaming(null)}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>Etiqueta de la sesión</DialogTitle>
            <DialogDescription>
              El id <span className="font-mono">{renaming?.id}</span> no cambia; la
              etiqueta es solo para reconocerla.
            </DialogDescription>
          </DialogHeader>
          <form
            onSubmit={(e) => {
              e.preventDefault();
              rename();
            }}
            className="space-y-4"
          >
            <Input
              autoFocus
              value={newLabel}
              onChange={(e) => setNewLabel(e.target.value)}
              placeholder="Sin etiqueta"
            />
            <DialogFooter>
              <Button type="button" variant="text" onClick={() => setRenaming(null)}>
                Cancelar
              </Button>
              <Button type="submit">Guardar</Button>
            </DialogFooter>
          </form>
        </DialogContent>
      </Dialog>
    </div>
  );
}
