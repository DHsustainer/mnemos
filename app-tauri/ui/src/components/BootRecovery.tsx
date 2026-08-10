import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { AlertTriangle, Copy, FileWarning, RotateCw, Save } from "lucide-react";
import { Button } from "@/components/ui/button";
import { friendlyError } from "@/lib/errors";

/**
 * Qué hacer cuando `boot` falla.
 *
 * Antes de esto no había nada: `bootError` se imprimía tal cual en la barra lateral
 * y el resto de la app quedaba deshabilitada sin ninguna acción disponible. Si la
 * causa era la guardia de clave (`WrongKey`/`MissingKey`, ver `crates/mnemos/src/
 * keyguard.rs`) o un YAML mal formado, la única salida era cerrar la app y arreglar
 * el fichero a mano en una terminal — justo lo que un producto de escritorio no
 * debería exigir.
 *
 * Esta pantalla sustituye la app entera mientras el arranque no funcione: traduce
 * el error a algo legible, ofrece reintentar, y —lo que de verdad la saca del
 * atolladero— deja ver y editar el config crudo sin salir de la ventana. Los tres
 * comandos que usa (`config_path`/`read_raw_config`/`write_raw_config`) están
 * escritos a propósito para no depender de que `boot` haya funcionado.
 */

type Diagnosis = { title: string; body: string; hint?: string };

/** Traduce el string de error de Rust a algo que no exige conocer el código fuente. */
export function diagnose(raw: string): Diagnosis {
  if (raw.includes("MNEMOS_KEY") && raw.includes("no corresponde")) {
    return {
      title: "La clave de cifrado no es la que abrió esta base la última vez",
      body: "Con la clave equivocada, Mnemos no puede saber si tus recuerdos siguen intactos, así que se niega a abrir en vez de arriesgarse a mezclarlos con datos ilegibles.",
      hint: "Revisa la variable de entorno MNEMOS_KEY, o el campo `encryption_key` del config de abajo. Si perdiste la clave, no hay forma de recuperar el contenido cifrado — pero puedes borrar `encryption_key` para dejar de exigirla en los recuerdos nuevos.",
    };
  }
  if (raw.includes("está cifrada y no se ha dado ninguna clave")) {
    return {
      title: "Esta base está cifrada y falta la clave",
      body: "Abrir sin clave escribiría contenido nuevo en claro mezclado con lo cifrado, y ya no podrías volver a leerlo todo con una sola clave — por eso Mnemos se niega antes de tocar nada.",
      hint: "Exporta MNEMOS_KEY con la clave que generaste, o añádela como `encryption_key` en el config de abajo.",
    };
  }
  if (raw.includes("no existe el fichero de configuración")) {
    return {
      title: "El fichero de configuración indicado no existe",
      body: raw,
      hint: "Puedes escribir uno nuevo con el editor de abajo, o borrar la ruta personalizada para usar la de siempre.",
    };
  }
  if (raw.toLowerCase().includes("yaml")) {
    return {
      title: "El config tiene un error de formato",
      body: raw,
      hint: "Revisa la indentación y las comillas en el editor de abajo — YAML es sensible a ambas.",
    };
  }
  return {
    title: "Mnemos no pudo arrancar",
    body: raw,
  };
}

export default function BootRecovery({
  error,
  onRetry,
}: {
  error: string;
  onRetry: () => void;
}) {
  const [path, setPath] = useState<string | null>(null);
  const [raw, setRaw] = useState<string | null>(null);
  const [showEditor, setShowEditor] = useState(false);
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);

  useEffect(() => {
    invoke<string>("config_path").then(setPath).catch(() => {});
  }, []);

  async function openEditor() {
    setShowEditor(true);
    if (raw === null) {
      try {
        setRaw(await invoke<string>("read_raw_config"));
      } catch (e) {
        setRaw(`# no se pudo leer el config: ${friendlyError(e)}`);
      }
    }
  }

  async function saveAndRetry() {
    if (raw === null) return;
    setSaving(true);
    setSaveError(null);
    try {
      await invoke("write_raw_config", { yaml: raw });
      onRetry();
    } catch (e) {
      setSaveError(friendlyError(e));
    } finally {
      setSaving(false);
    }
  }

  const d = diagnose(error);

  return (
    <div className="flex h-screen w-screen items-center justify-center overflow-auto bg-bg p-8">
      <div className="w-full max-w-xl space-y-5">
        <div className="flex items-start gap-3">
          <div className="mt-0.5 flex size-9 shrink-0 items-center justify-center rounded-full bg-danger/10">
            <AlertTriangle size={18} className="text-danger" />
          </div>
          <div className="space-y-1">
            <h1 className="text-sm font-semibold text-text">{d.title}</h1>
            <p className="text-xs leading-relaxed text-text-muted">{d.body}</p>
            {d.hint && (
              <p className="text-xs leading-relaxed text-text-dim">{d.hint}</p>
            )}
          </div>
        </div>

        {path && (
          <div className="flex items-center gap-2 rounded-md border border-border bg-surface px-3 py-2 text-xs">
            <FileWarning size={13} className="shrink-0 text-text-dim" />
            <code className="min-w-0 flex-1 truncate text-text-muted">{path}</code>
            <Button
              variant="ghost"
              size="icon-xs"
              onClick={() => {
                navigator.clipboard.writeText(path);
                setCopied(true);
                setTimeout(() => setCopied(false), 1500);
              }}
              title="Copiar ruta"
            >
              <Copy size={12} />
            </Button>
            {copied && <span className="text-text-dim">copiado</span>}
          </div>
        )}

        <div className="flex gap-2">
          <Button variant="default" size="sm" onClick={onRetry}>
            <RotateCw size={13} />
            Reintentar
          </Button>
          <Button variant="outline" size="sm" onClick={openEditor}>
            {showEditor ? "Editando el config" : "Editar el config aquí"}
          </Button>
        </div>

        {showEditor && (
          <div className="space-y-2">
            <textarea
              value={raw ?? "cargando…"}
              onChange={(e) => setRaw(e.target.value)}
              spellCheck={false}
              disabled={raw === null}
              className="h-[42vh] w-full rounded-md border border-border bg-surface p-3 font-mono text-xs text-text focus:border-warm focus:outline-none"
            />
            {saveError && (
              <p className="text-xs text-danger">
                No se pudo guardar: {saveError}
              </p>
            )}
            <Button
              variant="default"
              size="sm"
              onClick={saveAndRetry}
              disabled={saving || raw === null}
            >
              <Save size={13} />
              {saving ? "Guardando…" : "Guardar y reintentar"}
            </Button>
          </div>
        )}

        <details className="text-xs text-text-dim">
          <summary className="cursor-pointer select-none hover:text-text-muted">
            Error técnico completo
          </summary>
          <pre className="mt-2 max-h-40 overflow-auto whitespace-pre-wrap rounded-md border border-border bg-surface p-2 text-[0.6875rem] text-text-muted">
            {error}
          </pre>
        </details>
      </div>
    </div>
  );
}
