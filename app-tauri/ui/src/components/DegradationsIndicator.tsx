import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { AlertTriangle, RotateCw } from "lucide-react";

/**
 * Qué NO está haciendo Mnemos ahora mismo — visible en la propia app.
 *
 * `crates/mnemos-core/src/health.rs` existe desde la tanda de robustez y solo lo
 * veían `mnemos doctor` y `/health`: un humano en terminal, o un humano con curl.
 * Quien solo usara la GUI no tenía forma de enterarse de que, por ejemplo, el
 * binario no lleva `fastembed` y la búsqueda es solo por palabras — lo
 * descubriría por deducción, viendo que algo "no encuentra nada" sin saber por
 * qué. Este indicador es la puerta de esa información dentro de la propia app.
 */

type Severity = "info" | "degraded" | "risk";

type Degradation = {
  id: string;
  severity: Severity;
  what: string;
  why: string;
  fix: string;
};

const DOT: Record<Severity, string> = {
  risk: "bg-danger",
  degraded: "bg-warning",
  info: "bg-text-dim",
};

export default function DegradationsIndicator({ booted }: { booted: boolean }) {
  const [items, setItems] = useState<Degradation[] | null>(null);
  const [open, setOpen] = useState(false);
  const ref = useRef<HTMLDivElement>(null);

  async function load() {
    try {
      setItems(await invoke<Degradation[]>("degradations"));
    } catch {
      // Silencioso a propósito: este indicador es un extra informativo, no algo
      // de lo que la app dependa. Si falla, simplemente no aparece el badge.
    }
  }

  useEffect(() => {
    if (booted) load();
  }, [booted]);

  useEffect(() => {
    if (!open) return;
    function onClickOutside(e: MouseEvent) {
      if (ref.current && !ref.current.contains(e.target as Node)) setOpen(false);
    }
    document.addEventListener("mousedown", onClickOutside);
    return () => document.removeEventListener("mousedown", onClickOutside);
  }, [open]);

  if (!items || items.length === 0) return null;

  const worst: Severity = items.some((d) => d.severity === "risk")
    ? "risk"
    : items.some((d) => d.severity === "degraded")
    ? "degraded"
    : "info";

  return (
    <div ref={ref} className="relative">
      <button
        onClick={() => setOpen((o) => !o)}
        className="flex items-center gap-1.5 rounded-md px-1.5 py-1 text-xs text-text-muted hover:bg-surface-2"
        title="Qué no está funcionando al 100%"
      >
        <span className={`size-1.5 rounded-full ${DOT[worst]}`} />
        {items.length}
      </button>
      {open && (
        <div className="absolute bottom-full left-0 z-20 mb-2 w-72 space-y-2 rounded-md border border-border bg-surface p-3 shadow-lg">
          <div className="flex items-center justify-between">
            <span className="text-xs font-medium text-text">Degradaciones activas</span>
            <button
              onClick={load}
              className="rounded p-0.5 text-text-dim hover:text-text"
              title="Recargar"
            >
              <RotateCw size={12} />
            </button>
          </div>
          {items.map((d) => (
            <div key={d.id} className="space-y-1 border-t border-border pt-2 first:border-t-0 first:pt-0">
              <div className="flex items-start gap-1.5">
                <AlertTriangle
                  size={12}
                  className={`mt-0.5 shrink-0 ${
                    d.severity === "risk" ? "text-danger" : "text-text-dim"
                  }`}
                />
                <span className="text-xs text-text">{d.what}</span>
              </div>
              <p className="pl-[18px] text-[11px] leading-relaxed text-text-dim">
                {d.fix}
              </p>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}
