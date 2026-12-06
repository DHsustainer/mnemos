import { useEffect, useState } from "react";
import { FileText, Radio } from "lucide-react";
import { api, type MemorySources } from "@/lib/api";
import { friendlyError } from "@/lib/errors";
import { PaneHeader } from "@/components/ui/layout";
import { ErrorState, Loader } from "@/components/ui/states";
import ConnectPane from "@/components/ConnectPane";

/*
  Fuentes: qué alimenta la memoria y qué agentes pueden leerla.

  Son dos preguntas distintas y aquí se ven juntas a propósito. Un agente conectado
  por MCP *puede* grabar, pero solo los que tienen hooks lo hacen siempre; ver al lado
  «conectado» y «0 sesiones» es lo que delata a uno que lee sin aportar nada.
*/

const CLIENT_NAMES: Record<string, string> = {
  "claude-code": "Claude Code",
  "claude-desktop": "Claude Desktop",
  hermes: "Hermes",
  opencode: "OpenCode",
  default: "Mnemos (CLI y app)",
};

const plural = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;

export default function SourcesView({ booted }: { booted: boolean }) {
  const [sources, setSources] = useState<MemorySources | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!booted) return;
    api
      .sources()
      .then(setSources)
      .catch((e) => setError(friendlyError(e)));
  }, [booted]);

  return (
    <div className="flex h-full flex-col">
      <PaneHeader title="Fuentes" subtitle="Qué alimenta tu memoria y quién puede leerla" />
      <div className="flex-1 overflow-y-auto">
        <section className="border-b border-border px-4 py-4">
          <h2 className="mb-3 text-sm font-semibold text-text">Quién aporta</h2>
          {error && <ErrorState title="No se pudo leer el origen de la memoria" detail={error} />}
          {!sources && !error && <Loader className="justify-start" />}
          {sources && (
            <div className="grid grid-cols-[repeat(auto-fill,minmax(200px,1fr))] gap-3">
              {sources.clients.map((c) => (
                <div key={c.client} className="rounded-md bg-surface-2 px-3 py-2.5">
                  <div className="flex items-center gap-2 text-sm text-text">
                    <Radio size={13} className="text-success" />
                    {CLIENT_NAMES[c.client] ?? c.client}
                  </div>
                  <div className="mt-1 text-xs text-text-muted">
                    {plural(c.facts, "hecho", "hechos")} · {plural(c.sessions, "sesión", "sesiones")}
                  </div>
                  {c.last_seen && (
                    <div className="text-[11px] text-text-dim">
                      última sesión {new Date(c.last_seen).toLocaleDateString("es", { day: "numeric", month: "short" })}
                    </div>
                  )}
                </div>
              ))}
              <div className="rounded-md bg-surface-2 px-3 py-2.5">
                <div className="flex items-center gap-2 text-sm text-text">
                  <FileText size={13} className="text-text-muted" />
                  Segundo cerebro
                </div>
                <div className="mt-1 text-xs text-text-muted">{plural(sources.documents, "documento", "documentos")}</div>
              </div>
              {sources.unattributed_facts > 0 && (
                <div className="rounded-md bg-surface-2 px-3 py-2.5">
                  <div className="text-sm text-text">Sin procedencia</div>
                  <div className="mt-1 text-xs text-text-muted">{plural(sources.unattributed_facts, "hecho", "hechos")}</div>
                  <div className="text-[11px] text-text-dim">anteriores al registro de origen</div>
                </div>
              )}
            </div>
          )}
          <p className="mt-3 max-w-2xl text-[11px] leading-relaxed text-text-dim">
            Solo graban solos los agentes con hooks (hoy, Claude Code). Los demás conectados por MCP leen la
            memoria y escriben cuando el modelo decide usar una herramienta.
          </p>
        </section>
        <ConnectPane disabled={!booted} />
      </div>
    </div>
  );
}
