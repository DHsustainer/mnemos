import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { AlertCircle, Check, MessageSquare, SendHorizontal, Wrench } from "lucide-react";
import { Button } from "@/components/ui/button";
import { PAGE_INSET_X, PaneHeader } from "@/components/ui/layout";
import { EmptyState, Loader } from "@/components/ui/states";
import { friendlyError } from "@/lib/errors";
import Markdown from "./Markdown";

type Turn =
  | { role: "user"; text: string }
  | { role: "assistant"; text: string; tools: ToolEvent[]; streaming: boolean; error?: string };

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

function ToolChip({ tool }: { tool: ToolEvent }) {
  const Icon = tool.status === "error" ? AlertCircle : tool.status === "done" ? Check : Wrench;
  return (
    <div className="flex items-center gap-1.5 text-[11px]" title={tool.preview}>
      <Icon
        size={11}
        className={
          tool.status === "error"
            ? "text-danger"
            : tool.status === "done"
            ? "text-success"
            : "animate-pulse text-hot"
        }
      />
      <span className="font-mono text-text-muted">
        {tool.server}::{tool.tool}
      </span>
      {tool.preview && (
        <span className="max-w-[32ch] truncate text-text-dim">{tool.preview}</span>
      )}
    </div>
  );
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
  const inputRef = useRef<HTMLTextAreaElement>(null);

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

  // El campo crece con el texto hasta un tope, en vez de un `rows` fijo que o
  // sobra para una línea o se queda corto para un párrafo.
  useEffect(() => {
    const el = inputRef.current;
    if (!el) return;
    el.style.height = "0px";
    el.style.height = `${Math.min(el.scrollHeight, 200)}px`;
  }, [input]);

  async function send() {
    const text = input.trim();
    if (!text || disabled || busy) return;
    setInput("");
    setBusy(true);

    setTurns((t) => [
      ...t,
      { role: "user", text },
      { role: "assistant", text: "", tools: [], streaming: true },
    ]);

    const requestId = crypto.randomUUID();
    const topic = `mnemos://chat/${requestId}`;
    let unlisten: UnlistenFn | null = null;

    const patchLast = (fn: (last: Extract<Turn, { role: "assistant" }>) => Turn) =>
      setTurns((prev) => {
        const last = prev[prev.length - 1];
        if (!last || last.role !== "assistant") return prev;
        const copy = [...prev];
        copy[copy.length - 1] = fn({ ...last });
        return copy;
      });

    try {
      unlisten = await listen<ChatStreamPayload>(topic, (ev) => {
        const payload = ev.payload;
        patchLast((updated) => {
          switch (payload.kind) {
            case "text":
              updated.text += payload.text;
              break;
            case "tool_start":
              updated.tools = [
                ...updated.tools,
                { server: payload.server, tool: payload.tool, status: "started" },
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
              updated.error = payload.message;
              updated.streaming = false;
              break;
          }
          return updated;
        });
      });

      await invoke("chat_stream", { session, message: text, requestId });
    } catch (e) {
      patchLast((last) => ({ ...last, error: friendlyError(e), streaming: false }));
    } finally {
      if (unlisten) unlisten();
      setBusy(false);
      inputRef.current?.focus();
    }
  }

  return (
    <div className="flex h-full flex-col">
      <PaneHeader title="Chat" subtitle={`sesión ${session}`}>
        {busy && <Loader label="pensando" className="ml-auto" />}
      </PaneHeader>

      <div ref={scrollRef} className={`min-h-0 flex-1 overflow-y-auto py-5 ${PAGE_INSET_X}`}>
        <div className="mx-auto flex max-w-3xl flex-col gap-4">
          {turns.length === 0 && loadingHistory && (
            <Loader label="Recuperando la conversación" className="py-12" />
          )}
          {turns.length === 0 && !loadingHistory && (
            <EmptyState
              icon={MessageSquare}
              title={disabled ? "Arrancando Mnemos" : "¿Qué quieres hacer?"}
              description={
                disabled
                  ? "Un momento: se abre la memoria y se conectan los proveedores."
                  : "Todo lo que hables aquí queda en la memoria de esta sesión y, con el tiempo, se destila en hechos. Si no hay ningún modelo configurado, conéctalo en Ajustes."
              }
              className="py-16"
            />
          )}

          {turns.map((t, i) =>
            t.role === "user" ? (
              <div key={i} className="flex justify-end animate-rise">
                <div className="max-w-[78%] whitespace-pre-wrap rounded-2xl rounded-br-md bg-cold px-4 py-2.5 text-sm text-bg">
                  {t.text}
                </div>
              </div>
            ) : (
              <div key={i} className="flex justify-start animate-rise">
                <div className="max-w-[86%] space-y-2 rounded-2xl rounded-bl-md border border-border bg-surface px-4 py-3 text-sm text-text">
                  {t.tools.length > 0 && (
                    <div className="space-y-1">
                      {t.tools.map((tool, j) => (
                        <ToolChip key={j} tool={tool} />
                      ))}
                    </div>
                  )}
                  {t.text ? (
                    <div className="prose prose-invert prose-sm max-w-none">
                      <Markdown>{t.text}</Markdown>
                    </div>
                  ) : t.streaming ? (
                    <Loader />
                  ) : null}
                  {t.error && (
                    <div className="flex items-start gap-1.5 text-xs text-danger">
                      <AlertCircle size={13} className="mt-0.5 shrink-0" />
                      <span className="break-words">{t.error}</span>
                    </div>
                  )}
                </div>
              </div>
            )
          )}
        </div>
      </div>

      <div className={`border-t border-border py-3 ${PAGE_INSET_X}`}>
        <form
          className="mx-auto flex max-w-3xl items-end gap-2"
          onSubmit={(e) => {
            e.preventDefault();
            send();
          }}
        >
          <textarea
            ref={inputRef}
            rows={1}
            className="max-h-[200px] min-h-[38px] flex-1 resize-none rounded-lg border border-border bg-surface px-3 py-2 text-sm text-text placeholder-dim transition-colors hover:border-border-strong focus:border-warm focus:outline-none disabled:opacity-50"
            value={input}
            onChange={(e) => setInput(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && !e.shiftKey) {
                e.preventDefault();
                send();
              }
            }}
            placeholder={
              disabled ? "Arrancando…" : "Escribe a Mnemos — Enter envía, Shift+Enter salta de línea"
            }
            disabled={disabled || busy}
            aria-label="Mensaje"
          />
          <Button
            type="submit"
            size="icon"
            disabled={disabled || busy || !input.trim()}
            title="Enviar (Enter)"
            aria-label="Enviar"
          >
            <SendHorizontal />
          </Button>
        </form>
      </div>
    </div>
  );
}
