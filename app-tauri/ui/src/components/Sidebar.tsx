import type { Tab } from "../App";

const ITEMS: { id: Tab; label: string; icon: string }[] = [
  { id: "chat", label: "Chat", icon: "◇" },
  { id: "memory", label: "Memory", icon: "◈" },
  { id: "brain", label: "Brain", icon: "⬡" },
  { id: "sessions", label: "Sessions", icon: "▢" },
  { id: "skills", label: "Skills", icon: "✦" },
  { id: "settings", label: "Settings", icon: "⚙" },
];

export default function Sidebar({
  tab,
  onChange,
  booted,
  bootError,
  activeSession,
}: {
  tab: Tab;
  onChange: (t: Tab) => void;
  booted: boolean;
  bootError: string | null;
  activeSession: string;
}) {
  return (
    <aside className="w-60 border-r border-border bg-panel flex flex-col">
      <div className="p-4">
        <div className="text-lg font-semibold text-accent">Mnemos</div>
        <div className="text-xs text-muted">life &amp; code partner</div>
      </div>
      <nav className="flex-1 px-2">
        {ITEMS.map((it) => (
          <button
            key={it.id}
            onClick={() => onChange(it.id)}
            className={`w-full text-left px-3 py-2 rounded-md mb-1 text-sm flex items-center gap-2 ${
              tab === it.id
                ? "bg-border text-white"
                : "text-gray-300 hover:bg-border/50"
            }`}
          >
            <span className="text-accent/80 w-4 text-center">{it.icon}</span>
            <span>{it.label}</span>
          </button>
        ))}
      </nav>
      <div className="p-3 text-xs space-y-1 border-t border-border">
        <div className="text-muted truncate">
          session: <span className="text-gray-300">{activeSession}</span>
        </div>
        {bootError ? (
          <span className="text-red-400 break-words block">{bootError}</span>
        ) : booted ? (
          <span className="text-accent">● ready</span>
        ) : (
          <span className="text-muted">booting…</span>
        )}
      </div>
    </aside>
  );
}
