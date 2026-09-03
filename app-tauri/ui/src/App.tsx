import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import ChatPane from "./components/ChatPane";
import MemoryPane from "./components/MemoryPane";
import Sidebar, { NAV_ITEMS } from "./components/Sidebar";
import SkillsPane from "./components/SkillsPane";
import SettingsPane from "./components/SettingsPane";
import SessionsPane from "./components/SessionsPane";
import BrainPane from "./components/BrainPane";
import ConnectPane from "./components/ConnectPane";
import BootRecovery from "./components/BootRecovery";

export type Tab =
  | "chat"
  | "memory"
  | "skills"
  | "sessions"
  | "settings"
  | "brain"
  | "connect";

export default function App() {
  const [tab, setTab] = useState<Tab>("chat");
  const [booted, setBooted] = useState(false);
  const [bootError, setBootError] = useState<string | null>(null);
  const [activeSession, setActiveSession] = useState<string>("default");

  const attemptBoot = useCallback(() => {
    setBootError(null);
    invoke<string>("boot")
      .then(() => setBooted(true))
      .catch((e) => setBootError(String(e)));
  }, []);

  useEffect(() => {
    attemptBoot();
  }, [attemptBoot]);

  // Ctrl/⌘+1…7 cambia de sección. El número es la posición en la barra lateral,
  // que lo enseña al pasar el ratón — no hay que memorizar nada.
  useEffect(() => {
    function onKey(e: KeyboardEvent) {
      if (!(e.ctrlKey || e.metaKey) || e.altKey || e.shiftKey) return;
      const n = parseInt(e.key, 10);
      if (!Number.isInteger(n) || n < 1 || n > NAV_ITEMS.length) return;
      e.preventDefault();
      setTab(NAV_ITEMS[n - 1].id);
    }
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  // Un arranque fallido no es un estado de la barra lateral, es la app entera: nada
  // detrás de `boot` funciona (memoria, chat, skills — todo pasa por el mismo `App`
  // de Rust), así que mostrar los paneles deshabilitados y un error de una línea
  // dejaba al usuario sin ninguna acción posible salvo cerrar y editar el config a
  // mano en una terminal. Ver BootRecovery.
  if (bootError) {
    return <BootRecovery error={bootError} onRetry={attemptBoot} />;
  }

  return (
    <div className="flex h-screen w-screen overflow-hidden">
      <Sidebar
        tab={tab}
        onChange={setTab}
        booted={booted}
        activeSession={activeSession}
      />
      <main className="flex-1 overflow-hidden">
        {tab === "chat" && (
          <ChatPane disabled={!booted} session={activeSession} />
        )}
        {tab === "memory" && <MemoryPane session={activeSession} />}
        {tab === "skills" && (
          <SkillsPane session={activeSession} disabled={!booted} />
        )}
        {tab === "sessions" && (
          <SessionsPane
            disabled={!booted}
            active={activeSession}
            onSelect={setActiveSession}
          />
        )}
        {tab === "connect" && <ConnectPane disabled={!booted} />}
        {tab === "settings" && <SettingsPane disabled={!booted} />}
        {tab === "brain" && <BrainPane />}
      </main>
    </div>
  );
}
