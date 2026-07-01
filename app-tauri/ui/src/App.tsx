import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import ChatPane from "./components/ChatPane";
import MemoryPane from "./components/MemoryPane";
import Sidebar from "./components/Sidebar";
import SkillsPane from "./components/SkillsPane";
import SettingsPane from "./components/SettingsPane";
import SessionsPane from "./components/SessionsPane";
import BrainPane from "./components/BrainPane";

export type Tab = "chat" | "memory" | "skills" | "sessions" | "settings" | "brain";

export default function App() {
  const [tab, setTab] = useState<Tab>("chat");
  const [booted, setBooted] = useState(false);
  const [bootError, setBootError] = useState<string | null>(null);
  const [activeSession, setActiveSession] = useState<string>("default");

  useEffect(() => {
    invoke<string>("boot")
      .then(() => setBooted(true))
      .catch((e) => setBootError(String(e)));
  }, []);

  return (
    <div className="flex h-screen w-screen overflow-hidden">
      <Sidebar
        tab={tab}
        onChange={setTab}
        booted={booted}
        bootError={bootError}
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
        {tab === "settings" && <SettingsPane disabled={!booted} />}
        {tab === "brain" && <BrainPane />}
      </main>
    </div>
  );
}
