import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";

type Session = {
  id: string;
  label?: string;
  started_at: string;
  ended_at?: string;
};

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
  const [draft, setDraft] = useState({ id: "", label: "" });
  const [status, setStatus] = useState<string | null>(null);

  async function refresh() {
    try {
      setSessions(await invoke<Session[]>("sessions_list"));
    } catch (e) {
      setStatus(String(e));
    }
  }

  useEffect(() => {
    if (!disabled) refresh();
  }, [disabled]);

  async function create() {
    if (!draft.id.trim()) return;
    try {
      await invoke("session_upsert", {
        id: draft.id,
        label: draft.label || null,
      });
      setDraft({ id: "", label: "" });
      refresh();
    } catch (e) {
      setStatus(String(e));
    }
  }

  async function rename(id: string, label: string) {
    try {
      await invoke("session_upsert", { id, label });
      refresh();
    } catch (e) {
      setStatus(String(e));
    }
  }

  async function remove(id: string) {
    if (id === active) {
      setStatus("can't delete the active session — switch first");
      return;
    }
    try {
      await invoke("session_delete", { id });
      refresh();
    } catch (e) {
      setStatus(String(e));
    }
  }

  return (
    <div className="h-full overflow-auto p-6 space-y-4">
      <div className="border border-border bg-surface rounded p-3 flex flex-wrap gap-2 items-end">
        <div className="flex flex-col">
          <label className="text-xs text-text-muted">new session id</label>
          <input
            value={draft.id}
            onChange={(e) => setDraft({ ...draft, id: e.target.value })}
            placeholder="e.g. work, journal-2026-05-22"
            className="bg-bg border border-border rounded px-2 py-1 text-sm"
          />
        </div>
        <div className="flex flex-col">
          <label className="text-xs text-text-muted">label (optional)</label>
          <input
            value={draft.label}
            onChange={(e) => setDraft({ ...draft, label: e.target.value })}
            className="bg-bg border border-border rounded px-2 py-1 text-sm"
          />
        </div>
        <button
          onClick={create}
          className="text-xs px-3 py-1 rounded bg-cold text-bg"
          disabled={disabled}
        >
          create
        </button>
      </div>

      {status && (
        <div className="text-xs text-text-muted border border-border rounded px-2 py-1 bg-surface">
          {status}
        </div>
      )}

      <div className="space-y-2">
        {sessions.length === 0 && (
          <div className="text-text-muted text-sm">no sessions yet</div>
        )}
        {sessions.map((s) => (
          <div
            key={s.id}
            className={`border rounded p-3 text-sm flex justify-between items-center gap-3 ${
              s.id === active
                ? "border-cold bg-surface"
                : "border-border bg-surface"
            }`}
          >
            <div className="flex-1 min-w-0">
              <div className="font-medium truncate">
                {s.id}
                {s.id === active && (
                  <span className="ml-2 text-xs text-cold">● active</span>
                )}
              </div>
              <div className="text-xs text-text-muted">
                {s.label || "—"} · started {new Date(s.started_at).toLocaleString()}
              </div>
            </div>
            <div className="flex items-center gap-2">
              <button
                onClick={() => onSelect(s.id)}
                className="text-xs px-2 py-1 rounded border border-border hover:border-cold"
              >
                use
              </button>
              <button
                onClick={() => {
                  const next = prompt("new label", s.label || "");
                  if (next !== null) rename(s.id, next);
                }}
                className="text-xs px-2 py-1 rounded border border-border"
              >
                rename
              </button>
              <button
                onClick={() => remove(s.id)}
                className="text-xs px-2 py-1 rounded border border-border text-text-muted hover:text-danger"
              >
                delete
              </button>
            </div>
          </div>
        ))}
      </div>
    </div>
  );
}
