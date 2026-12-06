import { useCallback, useEffect, useState } from "react";
import { Check, CheckCheck, History, Network, Trash2 } from "lucide-react";
import { api, type ReviewFact, type SupersessionSuggestion } from "@/lib/api";
import { friendlyError } from "@/lib/errors";
import { Button } from "@/components/ui/button";
import { PaneHeader } from "@/components/ui/layout";
import { EmptyState, ErrorState, LoaderPanel } from "@/components/ui/states";

/*
  Revisión: lo que Mnemos ya no está seguro de saber.

  El decay baja la confianza de lo que nadie vuelve a confirmar y, bajo un umbral,
  lo marca para revisar. Aquí se decide: sigue siendo cierto (vuelve a confianza
  plena) u olvidarlo (se borra de verdad, también del disco).

  También llega aquí lo que un hecho nuevo parece contradecir. El juez solo propone:
  cerrar hechos solo salió mal, así que se enseña qué lo contradice y la persona dice
  «ya no es verdad» (pasa a la historia, no se borra) o «sigue siendo cierto».
*/

export default function ReviewView({ onOpenInGraph }: { onOpenInGraph: (id: string) => void }) {
  const [facts, setFacts] = useState<ReviewFact[] | null>(null);
  const [contradicted, setContradicted] = useState<Map<string, SupersessionSuggestion["by"]>>(new Map());
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState<Set<string>>(new Set());

  const load = useCallback(async () => {
    setError(null);
    try {
      const [list, proposals] = await Promise.all([api.review(), api.suggestions()]);
      const by = new Map(proposals.map((p) => [p.old_id, p.by]));
      // Lo contradicho primero: es lo que más probablemente ya no sea verdad.
      list.sort((a, b) => Number(by.has(b.id)) - Number(by.has(a.id)) || a.confidence - b.confidence);
      setContradicted(by);
      setFacts(list);
    } catch (e) {
      setError(friendlyError(e));
    }
  }, []);

  useEffect(() => {
    load();
  }, [load]);

  const act = async (id: string, fn: (id: string) => Promise<void>) => {
    setBusy((b) => new Set(b).add(id));
    try {
      await fn(id);
      setFacts((f) => f?.filter((x) => x.id !== id) ?? null);
    } catch (e) {
      setError(friendlyError(e));
    } finally {
      setBusy((b) => {
        const n = new Set(b);
        n.delete(id);
        return n;
      });
    }
  };

  const confirmAll = async () => {
    for (const f of facts ?? []) await act(f.id, api.confirmFact);
  };

  return (
    <div className="flex h-full flex-col">
      <PaneHeader
        title="Revisión"
        subtitle={facts ? `${facts.length} hechos con la confianza baja` : undefined}
      >
        {facts && facts.length > 1 && (
          <Button variant="secondary" size="sm" className="ml-auto" onClick={confirmAll}>
            <CheckCheck /> Todos siguen siendo ciertos
          </Button>
        )}
      </PaneHeader>

      <div className="flex-1 overflow-y-auto px-4 py-3">
        {error && <ErrorState className="mb-3" title="Algo falló" detail={error} />}
        {!facts && !error && <LoaderPanel />}
        {facts && facts.length === 0 && (
          <EmptyState
            icon={CheckCheck}
            title="Nada que revisar"
            description="Cuando un hecho lleva tiempo sin confirmarse y su confianza cae, aparece aquí."
          />
        )}
        {facts && facts.length > 0 && (
          <ul className="mx-auto max-w-3xl divide-y divide-border">
            {facts.map((f) => (
              <li key={f.id} className="flex items-start gap-3 py-2.5">
                <div className="min-w-0 flex-1 text-sm">
                  <span className="text-text-muted">{f.subject}</span>{" "}
                  <span className="font-medium text-warm">{f.predicate}</span>{" "}
                  <span className="break-words text-text">{f.object}</span>
                  <div className="mt-0.5 text-[11px] text-text-dim">
                    confianza <span className="text-warning">{Math.round(f.confidence * 100)}%</span> ·{" "}
                    {new Date(f.updated_at).toLocaleDateString("es", { day: "numeric", month: "short" })}
                  </div>
                  {contradicted.get(f.id) && (
                    <div className="mt-1 rounded bg-warning/10 px-2 py-1 text-[11px] text-warning">
                      Lo contradice: {contradicted.get(f.id)!.subject} {contradicted.get(f.id)!.predicate}{" "}
                      {contradicted.get(f.id)!.object}
                    </div>
                  )}
                </div>
                <div className="flex shrink-0 gap-1">
                  <Button
                    variant="ghost"
                    size="icon-sm"
                    title="Ver en el grafo"
                    aria-label={`Ver «${f.subject}» en el grafo`}
                    onClick={() => onOpenInGraph(f.subject)}
                  >
                    <Network />
                  </Button>
                  <Button
                    variant="secondary"
                    size="sm"
                    disabled={busy.has(f.id)}
                    onClick={() => act(f.id, api.confirmFact)}
                  >
                    <Check /> Sigue siendo cierto
                  </Button>
                  {contradicted.get(f.id) ? (
                    <Button
                      variant="ghost"
                      size="sm"
                      disabled={busy.has(f.id)}
                      title="Pasa a la historia: se sabe que fue verdad y hasta cuándo"
                      onClick={() => act(f.id, (id) => api.supersede(id, contradicted.get(id)!.id))}
                    >
                      <History /> Ya no es verdad
                    </Button>
                  ) : (
                    <Button
                      variant="ghost"
                      size="sm"
                      disabled={busy.has(f.id)}
                      onClick={() => act(f.id, api.forgetFact)}
                    >
                      <Trash2 /> Olvidar
                    </Button>
                  )}
                </div>
              </li>
            ))}
          </ul>
        )}
      </div>
    </div>
  );
}
