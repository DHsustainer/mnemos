import { ListChecks, Network, Plug, Settings, type LucideIcon } from "lucide-react";
import DegradationsIndicator from "./DegradationsIndicator";

/*
  Navegación: una columna estrecha de iconos con su nombre debajo.

  Estrecha a propósito: la app gira alrededor del grafo y cada píxel que no ocupa
  la barra es lienzo. Cuatro secciones, en el orden en que se usan: mirar, corregir,
  ver de dónde viene, configurar.
*/

export type View = "graph" | "review" | "sources" | "settings";

export const NAV_ITEMS: { id: View; label: string; hint: string; icon: LucideIcon }[] = [
  { id: "graph", label: "Grafo", hint: "Lo que Mnemos sabe y cómo se conecta", icon: Network },
  { id: "review", label: "Revisar", hint: "Hechos con la confianza baja", icon: ListChecks },
  { id: "sources", label: "Fuentes", hint: "Qué alimenta la memoria y quién la lee", icon: Plug },
  { id: "settings", label: "Ajustes", hint: "Configuración y mantenimiento", icon: Settings },
];

/** Marca del logo: las tres capas de memoria (Hot, Warm, Cold) en anillos. */
function LogoMark({ size = 26 }: { size?: number }) {
  return (
    <svg viewBox="0 0 128 128" width={size} height={size} aria-hidden>
      <circle
        cx="64" cy="64" r="52" fill="none"
        stroke="hsl(var(--hot))" strokeWidth="9" strokeLinecap="round"
        strokeDasharray="74 34.9" strokeDashoffset="20"
        transform="rotate(-90 64 64)"
      />
      <circle
        cx="64" cy="64" r="34" fill="none"
        stroke="hsl(var(--warm))" strokeWidth="8" strokeLinecap="round"
        strokeDasharray="168 45.6" strokeDashoffset="22"
        transform="rotate(-90 64 64)"
      />
      <circle cx="64" cy="64" r="16.5" fill="hsl(var(--cold))" />
    </svg>
  );
}

const isMac = typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.platform);

export default function Rail({
  view,
  onChange,
  booted,
  reviewCount,
}: {
  view: View;
  onChange: (v: View) => void;
  booted: boolean;
  reviewCount: number;
}) {
  return (
    <aside className="flex w-[72px] shrink-0 flex-col items-center border-r border-border bg-surface py-3">
      <div className="mb-4" title="Mnemos — memoria para cualquier IA">
        <LogoMark />
      </div>

      <nav className="flex flex-1 flex-col gap-1" aria-label="Secciones">
        {NAV_ITEMS.map((it, i) => {
          const active = view === it.id;
          const Icon = it.icon;
          return (
            <button
              key={it.id}
              type="button"
              onClick={() => onChange(it.id)}
              title={`${it.hint} (${isMac ? "⌘" : "Ctrl"}+${i + 1})`}
              aria-current={active ? "page" : undefined}
              className={`relative flex w-14 flex-col items-center gap-1 rounded-md py-2 text-[10px] transition-colors ${
                active ? "bg-surface-2 text-text" : "text-text-dim hover:bg-surface-2/60 hover:text-text-muted"
              }`}
            >
              <Icon size={17} className={active ? "text-primary" : undefined} />
              {it.label}
              {it.id === "review" && reviewCount > 0 && (
                <span className="absolute right-1.5 top-1 min-w-4 rounded-full bg-warning px-1 text-[9px] font-semibold leading-4 text-bg">
                  {reviewCount > 99 ? "99+" : reviewCount}
                </span>
              )}
            </button>
          );
        })}
      </nav>

      <div className="flex flex-col items-center gap-2">
        <DegradationsIndicator booted={booted} />
        <span
          title={booted ? "Mnemos listo" : "Mnemos arrancando…"}
          className={`size-2 rounded-full ${booted ? "bg-success" : "animate-pulse bg-warning"}`}
        />
      </div>
    </aside>
  );
}
