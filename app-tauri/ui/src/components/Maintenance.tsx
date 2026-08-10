import { useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Copy, RotateCw } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Field, Section } from "@/components/ui/layout";

/**
 * Mantenimiento: decay, reindex, backup/restore, compact, sincronización, clave.
 *
 * Todo esto existía en el CLI y no en la GUI — quien solo usara la app de escritorio
 * no podía podar, respaldar, sincronizar ni generar una clave sin bajar a una
 * terminal. Cada acción reporta lo que hizo de verdad (los `Report` que devuelve el
 * motor), no solo "listo" — para que no haga falta salir a `mnemos doctor` a
 * comprobar el resultado.
 */

type RunState = "idle" | "running" | "done" | "error";

/** Un botón de acción con su propio estado de "corriendo/hecho/error" y resultado
 *  legible — el mismo patrón se repite varias veces abajo, así que vive una vez.
 *  Ninguna de estas acciones es destructiva por sí sola (a diferencia de
 *  restaurar, que sobrescribe la base en marcha y por eso tiene su propio botón
 *  con confirmación de doble click más abajo). */
function Action({
  label,
  hint,
  onRun,
}: {
  label: string;
  hint: string;
  onRun: () => Promise<string>;
}) {
  const [state, setState] = useState<RunState>("idle");
  const [result, setResult] = useState<string | null>(null);

  async function run() {
    setState("running");
    setResult(null);
    try {
      const r = await onRun();
      setResult(r);
      setState("done");
    } catch (e) {
      setResult(String(e));
      setState("error");
    }
  }

  return (
    <div className="flex flex-col gap-1.5 border-b border-border py-3 last:border-b-0">
      <div className="flex items-center gap-3">
        <div className="min-w-0 flex-1">
          <div className="text-sm text-text">{label}</div>
          <div className="text-xs text-text-dim">{hint}</div>
        </div>
        <Button
          variant="outline"
          size="sm"
          onClick={run}
          disabled={state === "running"}
        >
          {state === "running" ? "…" : label}
        </Button>
      </div>
      {result && (
        <pre
          className={`whitespace-pre-wrap rounded-md border p-2 text-[0.6875rem] leading-relaxed ${
            state === "error"
              ? "border-danger/30 bg-danger/5 text-danger"
              : "border-border bg-surface text-text-muted"
          }`}
        >
          {result}
        </pre>
      )}
    </div>
  );
}

export default function Maintenance() {
  const [syncDir, setSyncDir] = useState("");
  const [syncRemote, setSyncRemote] = useState("");
  const [restorePath, setRestorePath] = useState("");
  const [newKey, setNewKey] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);

  const dirArg = syncDir.trim() ? { dir: syncDir.trim() } : {};

  return (
    <div className="space-y-6">
      <Section
        title="Memoria"
        description="Decaimiento de confianza, reincrustado tras cambiar de modelo, VACUUM."
      >
        <Action
          label="Aplicar decay"
          hint="Baja la confianza de los facts según su antigüedad; borra los que caen por debajo del mínimo."
          onRun={async () => {
            const r = await invoke<{
              facts_decayed: number;
              facts_pruned: number;
              facts_marked_review: number;
            }>("run_decay", { dryRun: false });
            return `decayed=${r.facts_decayed} pruned=${r.facts_pruned} marcados para revisar=${r.facts_marked_review}`;
          }}
        />
        <Action
          label="Reincrustar"
          hint="Recalcula los vectores de facts + core con el embedder actual. Necesario tras cambiar de modelo."
          onRun={async () => {
            const r = await invoke<{
              model_id: string;
              facts_reindexed: number;
              core_reindexed: number;
              errors: number;
            }>("run_reindex");
            return `modelo=${r.model_id} facts=${r.facts_reindexed} core=${r.core_reindexed} errores=${r.errors}`;
          }}
        />
        <Action
          label="Compactar"
          hint="VACUUM — reclama espacio en disco tras muchos borrados."
          onRun={async () => {
            await invoke("run_compact");
            return "compactada";
          }}
        />
      </Section>

      <Section
        title="Backup"
        description="Copia el fichero .db. No es un volcado transaccional: evita hacerlo con escrituras en curso."
      >
        <Action
          label="Hacer backup"
          hint="Se guarda en ~/.mnemos/backups/ con la fecha en el nombre."
          onRun={async () => {
            const path = await invoke<string>("run_backup", {});
            return `guardado en ${path}`;
          }}
        />
        <div className="flex items-end gap-2 py-3">
          <div className="flex-1">
            <Field label="Restaurar desde" hint="Ruta a un fichero .db de backup.">
              <Input
                value={restorePath}
                onChange={(e) => setRestorePath(e.target.value)}
                placeholder="/home/tu-usuario/.mnemos/backups/mnemos-2026-01-01_120000.db"
              />
            </Field>
          </div>
          <RestoreButton path={restorePath} />
        </div>
      </Section>

      <Section
        title="Sincronización"
        description="Exporta a un repo git y lo comparte entre máquinas. Los borrados viajan como lápidas: no resucitan al sincronizar."
      >
        <div className="flex items-end gap-2 pb-3">
          <div className="flex-1">
            <Field label="Directorio de sync" hint="Vacío = el de siempre (config o ~/.mnemos/sync).">
              <Input value={syncDir} onChange={(e) => setSyncDir(e.target.value)} placeholder="~/.mnemos/sync" />
            </Field>
          </div>
        </div>
        <Action
          label="Estado"
          hint="git status del repo de sync."
          onRun={async () => invoke<string>("sync_status", dirArg)}
        />
        <div className="flex items-end gap-2 py-3">
          <div className="flex-1">
            <Field label="URL remota (solo para init)" hint="git@... o https://...">
              <Input value={syncRemote} onChange={(e) => setSyncRemote(e.target.value)} placeholder="opcional" />
            </Field>
          </div>
        </div>
        <Action
          label="Inicializar repo"
          hint="Crea el repo de sync la primera vez. No hace nada si ya existe."
          onRun={async () => invoke<string>("sync_init", { ...dirArg, remote: syncRemote.trim() || null })}
        />
        <Action
          label="Publicar (push)"
          hint="Exporta el estado actual, comitea y publica al remoto."
          onRun={async () => {
            const r = await invoke<{ message: string; facts: number; core: number; notes: number; edges: number }>(
              "sync_push",
              dirArg
            );
            return `${r.message} — facts=${r.facts} core=${r.core} notes=${r.notes} edges=${r.edges}`;
          }}
        />
        <Action
          label="Sincronizar (pull)"
          hint="Trae lo publicado por otras máquinas, incluidos los borrados."
          onRun={async () => {
            const r = await invoke<{ message: string; facts: number; core: number; notes: number; edges: number }>(
              "sync_pull",
              dirArg
            );
            return `${r.message} — facts=${r.facts} core=${r.core} notes=${r.notes} edges=${r.edges}`;
          }}
        />
      </Section>

      <Section title="Cifrado" description="Genera una clave — no se activa sola: pégala en el config y reinicia.">
        <div className="flex items-center gap-2 py-3">
          <Button
            variant="outline"
            size="sm"
            onClick={async () => setNewKey(await invoke<string>("generate_encryption_key"))}
          >
            Generar clave
          </Button>
          {newKey && (
            <>
              <code className="min-w-0 flex-1 truncate rounded-md border border-border bg-surface px-2 py-1 text-[0.6875rem] text-text-muted">
                {newKey}
              </code>
              <Button
                variant="ghost"
                size="icon-sm"
                onClick={() => {
                  navigator.clipboard.writeText(newKey);
                  setCopied(true);
                  setTimeout(() => setCopied(false), 1500);
                }}
              >
                <Copy size={13} />
              </Button>
              {copied && <span className="text-xs text-text-dim">copiada</span>}
            </>
          )}
        </div>
        {newKey && (
          <p className="pb-1 text-xs text-text-dim">
            Guárdala ya: sin ella el contenido cifrado con esta clave no se puede
            recuperar. Pégala como <code>encryption_key</code> en el config (pestaña
            JSON) o expórtala como <code>MNEMOS_KEY</code>, y reinicia.
          </p>
        )}
      </Section>
    </div>
  );
}

/** Restaurar sobrescribe la base en marcha — el único botón de esta pantalla que
 *  puede perder datos si se pulsa por error, así que exige el patrón de doble click
 *  igual que `Action`, pero fuera de ese componente porque necesita leer `path`. */
function RestoreButton({ path }: { path: string }) {
  const [armed, setArmed] = useState(false);
  const [state, setState] = useState<RunState>("idle");
  const [result, setResult] = useState<string | null>(null);

  async function run() {
    if (!path.trim()) return;
    if (!armed) {
      setArmed(true);
      setTimeout(() => setArmed(false), 3000);
      return;
    }
    setArmed(false);
    setState("running");
    setResult(null);
    try {
      const r = await invoke<string>("run_restore", { from: path.trim() });
      setResult(r);
      setState("done");
    } catch (e) {
      setResult(String(e));
      setState("error");
    }
  }

  return (
    <div className="flex flex-col items-end gap-1">
      <Button
        variant="destructive"
        size="sm"
        onClick={run}
        disabled={!path.trim() || state === "running"}
      >
        {state === "running" ? <RotateCw size={13} className="animate-spin" /> : null}
        {armed ? "Confirmar: SOBRESCRIBE la base actual" : "Restaurar"}
      </Button>
      {result && (
        <p className={`text-xs ${state === "error" ? "text-danger" : "text-text-dim"}`}>{result}</p>
      )}
    </div>
  );
}
