import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { friendlyError } from "@/lib/errors";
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

/** Cuántos episodios recientes se piden al restaurar. Generoso pero acotado: no hay
 *  paginación hacia atrás aquí, así que una conversación más larga que esto pierde
 *  el principio — aceptable para una vista de "sigue donde lo dejaste", no pensada
 *  para releer un historial entero. */
const HISTORY_LIMIT = 100;

/** `hot().recent_offset` solo conoce `Role` (user/assistant/system/tool); `Turn`
 *  solo modela user/assistant, que es lo único que la conversación necesita mostrar
 *  al restaurar — el detalle de qué herramientas se llamaron ya no está disponible
 *  una vez pasó el turno en vivo, y reconstruirlo desde el episodio no aporta nada
 *  que el propio texto no diga. */
function episodeToTurn(role: string, text: string): Turn | null {
  if (role === "user") return { role: "user", text };
  if (role === "assistant") return { role: "assistant", text, tools: [], streaming: false };
  return null;
}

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
  const [loadingHistory, setLoadingHistory] = useState(false);
  const scrollRef = useRef<HTMLDivElement>(null);

  // Restaura el historial al entrar a una sesión o cambiar de una a otra — antes
  // esto no existía y cambiar de pestaña, o simplemente reabrir la app, vaciaba la
  // conversación visible aunque el motor la siguiera guardando en Hot.
  //
  // Depende también de `disabled`: al montar la app, `boot` todavía no ha terminado
  // y este componente ya está montado, así que sin este guard la primera petición
  // fallaría contra un backend sin arrancar y —al no depender de `disabled`— nunca
  // se reintentaría cuando el arranque sí termina.
  useEffect(() => {
    if (disabled) return;
    let cancelled = false;
    setTurns([]);
    setLoadingHistory(true);
    invoke<{ items: { role: string; content: string }[] }>("recent_memory", {
      session,
      limit: HISTORY_LIMIT,
    })
      .then((page) => {
        if (cancelled) return;
        // La consulta viene del más nuevo al más viejo (para paginar hacia atrás);
        // una conversación se lee de arriba abajo, así que se invierte aquí.
        const restored = page.items
          .slice()
          .reverse()
          .map((e) => episodeToTurn(e.role, e.content))
          .filter((t): t is Turn => t !== null);
        setTurns(restored);
      })
      .catch(() => {
        // Sin historial que restaurar no es un error que deba interrumpir el chat:
        // sesión nueva, o el store aún no tiene nada para esta — se empieza en blanco.
      })
      .finally(() => {
        if (!cancelled) setLoadingHistory(false);
      });
    return () => {
      cancelled = true;
    };
  }, [session, disabled]);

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
          text: last.text + `\n[error: ${friendlyError(e)}]`,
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
        {turns.length === 0 && loadingHistory && (
          <div className="text-text-muted text-sm">Loading conversation…</div>
        )}
        {turns.length === 0 && !loadingHistory && (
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
