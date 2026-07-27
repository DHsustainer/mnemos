import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import Markdown from "./Markdown";

type Turn =
  | { role: "user"; text: string }
  | { role: "assistant"; text: string; tools: ToolEvent[]; streaming: boolean };

type ToolEvent = {
  server: string;
  tool: string;
  status: "started" | "done" | "error";
  preview?: string;
};

type ChatStreamPayload =
  | { kind: "text"; text: string }
  | { kind: "tool_start"; server: string; tool: string; input: unknown }
  | {
      kind: "tool_end";
      server: string;
      tool: string;
      is_error: boolean;
      output_preview: string;
    }
  | { kind: "done" }
  | { kind: "error"; message: string };

export default function ChatPane({
  disabled,
  session,
}: {
  disabled: boolean;
  session: string;
}) {
  const [turns, setTurns] = useState<Turn[]>([]);
  const [input, setInput] = useState("");
  const [busy, setBusy] = useState(false);
  const scrollRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (scrollRef.current) {
      scrollRef.current.scrollTop = scrollRef.current.scrollHeight;
    }
  }, [turns]);

  async function send() {
    const text = input.trim();
    if (!text || disabled || busy) return;
    setInput("");
    setBusy(true);

    setTurns((t) => [...t, { role: "user", text }]);
    setTurns((t) => [
      ...t,
      { role: "assistant", text: "", tools: [], streaming: true },
    ]);

    const requestId = crypto.randomUUID();
    const topic = `mnemos://chat/${requestId}`;
    let unlisten: UnlistenFn | null = null;
    try {
      unlisten = await listen<ChatStreamPayload>(topic, (ev) => {
        setTurns((prev) => {
          const last = prev[prev.length - 1];
          if (!last || last.role !== "assistant") return prev;
          const updated = { ...last };
          const payload = ev.payload;
          switch (payload.kind) {
            case "text":
              updated.text += payload.text;
              break;
            case "tool_start":
              updated.tools = [
                ...updated.tools,
                {
                  server: payload.server,
                  tool: payload.tool,
                  status: "started",
                },
              ];
              break;
            case "tool_end":
              updated.tools = updated.tools.map((t, i, arr) =>
                i === arr.length - 1
                  ? {
                      ...t,
                      status: payload.is_error ? "error" : "done",
                      preview: payload.output_preview,
                    }
                  : t
              );
              break;
            case "done":
              updated.streaming = false;
              break;
            case "error":
              updated.text += `\n[error: ${payload.message}]`;
              updated.streaming = false;
              break;
          }
          const copy = [...prev];
          copy[copy.length - 1] = updated;
          return copy;
        });
      });

      await invoke("chat_stream", {
        session,
        message: text,
        requestId,
      });
    } catch (e) {
      setTurns((prev) => {
        const last = prev[prev.length - 1];
        if (!last || last.role !== "assistant") return prev;
        const copy = [...prev];
        copy[copy.length - 1] = {
          ...last,
          text: last.text + `\n[error: ${String(e)}]`,
          streaming: false,
        };
        return copy;
      });
    } finally {
      if (unlisten) unlisten();
      setBusy(false);
    }
  }

  return (
    <div className="flex h-full flex-col">
      <div ref={scrollRef} className="flex-1 overflow-auto p-6 space-y-4">
        {turns.length === 0 && (
          <div className="text-text-muted text-sm">
            Configure a provider + API key in Settings, then ask anything.
          </div>
        )}
        {turns.map((t, i) => (
          <div
            key={i}
            className={t.role === "user" ? "text-right" : "text-left"}
          >
            <div
              className={`inline-block max-w-[80%] px-4 py-2 rounded-2xl text-sm align-top ${
                t.role === "user"
                  ? "bg-cold text-bg whitespace-pre-wrap"
                  : "bg-surface border border-border text-text prose prose-invert prose-sm max-w-none"
              }`}
            >
              {t.role === "assistant" ? (
                t.text ? (
                  <Markdown>{t.text}</Markdown>
                ) : t.streaming ? (
                  <span className="text-text-muted">…</span>
                ) : null
              ) : (
                t.text
              )}
              {t.role === "assistant" && t.tools.length > 0 && (
                <div className="mt-2 text-xs text-text-muted space-y-1">
                  {t.tools.map((tool, j) => (
                    <div key={j} className="flex items-center gap-1">
                      <span
                        className={
                          tool.status === "error"
                            ? "text-danger"
                            : tool.status === "done"
                            ? "text-cold"
                            : "text-yellow-400"
                        }
                      >
                        ●
                      </span>
                      <span>
                        {tool.server}::{tool.tool}
                      </span>
                      {tool.preview && (
                        <span className="text-text-muted/70 truncate max-w-[24ch]">
                          {tool.preview}
                        </span>
                      )}
                    </div>
                  ))}
                </div>
              )}
            </div>
          </div>
        ))}
      </div>
      <div className="border-t border-border p-4">
        <div className="flex gap-2">
          <textarea
            className="flex-1 resize-none bg-surface border border-border rounded-md px-3 py-2 text-sm focus:outline-none focus:border-cold"
            rows={2}
            value={input}
            onChange={(e) => setInput(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && !e.shiftKey) {
                e.preventDefault();
                send();
              }
            }}
            placeholder={
              disabled
                ? "booting…"
                : "Message Mnemos…  (Enter to send, Shift+Enter for newline)"
            }
            disabled={disabled || busy}
          />
          <button
            onClick={send}
            disabled={disabled || busy}
            className="px-4 py-2 rounded-md bg-cold text-bg text-sm font-medium disabled:opacity-50"
          >
            {busy ? "…" : "Send"}
          </button>
        </div>
      </div>
    </div>
  );
}
