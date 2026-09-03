import {
  History,
  Layers,
  MessageSquare,
  Network,
  Plug,
  Settings,
  Sparkles,
  type LucideIcon,
} from "lucide-react";
import type { Tab } from "../App";
import DegradationsIndicator from "./DegradationsIndicator";

/** Orden de la barra = orden de los atajos Ctrl/⌘+1…7 (ver App.tsx). */
export const NAV_ITEMS: { id: Tab; label: string; hint: string; icon: LucideIcon }[] = [
  { id: "chat", label: "Chat", hint: "Conversar con el agente", icon: MessageSquare },
  { id: "memory", label: "Memoria", hint: "Las tres capas de memoria", icon: Layers },
  { id: "brain", label: "Cerebro", hint: "Grafo de notas y tareas", icon: Network },
  { id: "sessions", label: "Sesiones", hint: "Cambiar de sesión", icon: History },
  { id: "skills", label: "Skills", hint: "Habilidades activas", icon: Sparkles },
  { id: "connect", label: "Conectar", hint: "Mnemos con cualquier IA", icon: Plug },
  { id: "settings", label: "Ajustes", hint: "Configuración", icon: Settings },
];

/**
 * Marca del logo sin la placa: la barra ya tiene fondo, y el rectángulo
 * redondeado del icono de escritorio aquí solo metería una caja dentro de otra.
 */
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

// Un arranque fallido ya no llega aquí: App.tsx sustituye la app entera por
// BootRecovery en ese caso, así que este componente solo necesita distinguir
// "arrancando" de "listo".
function Status({ booted }: { booted: boolean }) {
  return (
    <div className="flex items-center gap-2">
      <span
        className={`size-1.5 rounded-full ${
          booted ? "bg-success" : "bg-warning animate-pulse"
        }`}
      />
      <span className={booted ? "text-success" : "text-text-muted"}>
        {booted ? "listo" : "arrancando…"}
      </span>
    </div>
  );
}

const isMac =
  typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.platform);

export default function Sidebar({
  tab,
  onChange,
  booted,
  activeSession,
}: {
  tab: Tab;
  onChange: (t: Tab) => void;
  booted: boolean;
  activeSession: string;
}) {
  return (
    <aside className="flex w-60 shrink-0 flex-col border-r border-border bg-surface">
      <div className="flex items-center gap-2.5 px-4 py-4">
        <LogoMark />
        <div className="leading-tight">
          <div className="text-sm font-semibold text-text">Mnemos</div>
          <div className="text-[11px] text-text-dim">memoria para cualquier IA</div>
        </div>
      </div>

      <nav className="flex-1 space-y-0.5 px-2" aria-label="Secciones">
        {NAV_ITEMS.map((it, i) => {
          const active = tab === it.id;
          const Icon = it.icon;
          return (
            <button
              key={it.id}
              onClick={() => onChange(it.id)}
              title={`${it.hint} (${isMac ? "⌘" : "Ctrl"}+${i + 1})`}
              aria-current={active ? "page" : undefined}
              className={`group relative flex w-full cursor-pointer items-center gap-2.5 rounded-md px-3 py-2 text-sm transition-colors ${
                active
                  ? "bg-surface-2 text-text"
                  : "text-text-muted hover:bg-surface-2/60 hover:text-text"
              }`}
            >
              {/* Barra de acento: la pestaña activa no depende solo del cambio
                  de fondo, que a este contraste se distingue poco. */}
              <span
                className={`absolute left-0 top-1/2 h-4 w-0.5 -translate-y-1/2 rounded-r-full bg-primary transition-opacity ${
                  active ? "opacity-100" : "opacity-0"
                }`}
              />
              <Icon
                size={15}
                className={
                  active
                    ? "text-primary"
                    : "text-text-dim group-hover:text-text-muted"
                }
              />
              <span>{it.label}</span>
              <span className="ml-auto font-mono text-[10px] text-text-dim opacity-0 transition-opacity group-hover:opacity-100">
                {i + 1}
              </span>
            </button>
          );
        })}
      </nav>

      <div className="space-y-2 border-t border-border p-3 text-xs">
        <div className="flex items-center gap-1.5 text-text-dim">
          <span className="shrink-0">sesión</span>
          <span
            className="truncate rounded bg-surface-2 px-1.5 py-0.5 font-mono text-[11px] text-text-muted"
            title={activeSession}
          >
            {activeSession}
          </span>
        </div>
        <div className="flex items-center justify-between">
          <Status booted={booted} />
          <DegradationsIndicator booted={booted} />
        </div>
      </div>
    </aside>
  );
}
