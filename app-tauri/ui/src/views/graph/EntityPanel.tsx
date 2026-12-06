import { useEffect, useMemo, useState } from "react";
import { ArrowRight, Check, FileText, FolderGit2, GitMerge, Trash2, User, Box, X } from "lucide-react";
import { api, displayLabel, type EntityDetail, type EntityFact, type GraphNode, type HistoricFact, type KnowledgeGraph } from "@/lib/api";
import { friendlyError } from "@/lib/errors";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { ErrorState, Loader } from "@/components/ui/states";
import { cn } from "@/lib/utils";

/*
  Ficha de un nodo: qué se sabe de él, de dónde salió cada cosa, y cómo corregirlo.

  Es la otra mitad del grafo. El lienzo enseña *que* dos cosas están conectadas; la
  ficha enseña *por qué* (el hecho exacto, su proyecto, su agente, su confianza) y
  deja olvidarlo, confirmarlo o decir «esto es lo mismo que aquello».
*/

interface Props {
  id: string;
  graph: KnowledgeGraph;
  onNavigate: (id: string) => void;
  onClose: () => void;
  /** Algo cambió en la memoria: hay que volver a pedir el grafo. */
  onChanged: () => void;
}

const KIND_META = {
  user: { icon: User, label: "Tú", badge: "cold" },
  entity: { icon: Box, label: "Entidad", badge: "warm" },
  project: { icon: FolderGit2, label: "Proyecto", badge: "hot" },
  document: { icon: FileText, label: "Documento", badge: "neutral" },
} as const;

function fmtDate(iso: string): string {
  const d = new Date(iso);
  return Number.isNaN(d.getTime())
    ? iso
    : d.toLocaleDateString("es", { day: "numeric", month: "short", year: "numeric" });
}

function agentLabel(agent: string): string {
  if (agent === "consolidator") return "destilado";
  if (agent === "unknown") return "origen desconocido";
  if (agent.startsWith("mcp:")) return `MCP · ${agent.slice(4)}`;
  return agent;
}

export default function EntityPanel({ id, graph, onNavigate, onClose, onChanged }: Props) {
  const [detail, setDetail] = useState<EntityDetail | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [reload, setReload] = useState(0);

  const node = graph.nodes.find((n) => n.id === id);
  const isDocument = id.startsWith("doc:");

  useEffect(() => {
    let alive = true;
    if (isDocument) {
      setLoading(false);
      setDetail(null);
      return;
    }
    setLoading(true);
    setError(null);
    api
      .entity(id)
      .then((d) => alive && setDetail(d))
      .catch((e) => alive && setError(friendlyError(e)))
      .finally(() => alive && setLoading(false));
    return () => {
      alive = false;
    };
  }, [id, isDocument, reload]);

  const changed = () => {
    setReload((r) => r + 1);
    onChanged();
  };

  const kind = detail?.kind ?? node?.kind ?? "entity";
  const meta = KIND_META[kind];
  const Icon = meta.icon;
  const title = detail ? displayLabel({ id: detail.id, label: detail.label, kind }) : node ? displayLabel(node) : id;

  return (
    <aside
      aria-label={`Ficha de ${title}`}
      className="flex h-full w-[400px] shrink-0 flex-col border-l border-border bg-surface"
    >
      <header className="flex items-start gap-3 border-b border-border px-4 py-3">
        <div className="mt-0.5 flex size-8 shrink-0 items-center justify-center rounded-md bg-surface-2">
          <Icon size={16} className="text-text-muted" />
        </div>
        <div className="min-w-0 flex-1">
          <h2 className="break-words text-sm font-semibold text-text">{title}</h2>
          <div className="mt-1 flex flex-wrap items-center gap-1.5">
            <Badge variant={meta.badge}>{meta.label}</Badge>
            {detail && <span className="text-[11px] text-text-dim">{detail.facts.length} hechos</span>}
            {node && node.degree > 0 && (
              <span className="text-[11px] text-text-dim">· {node.degree} conexiones</span>
            )}
          </div>
        </div>
        <Button variant="ghost" size="icon-sm" onClick={onClose} aria-label="Cerrar ficha">
          <X />
        </Button>
      </header>

      <div className="flex-1 overflow-y-auto">
        {loading && <Loader className="py-10" />}
        {error && <ErrorState className="m-4" title="No se pudo cargar la ficha" detail={error} />}
        {isDocument && node && <DocumentBody node={node} graph={graph} onNavigate={onNavigate} />}
        {!loading && !error && !isDocument && !detail && (
          <p className="p-4 text-xs text-text-dim">No quedan hechos sobre esto. Quizá se olvidaron.</p>
        )}
        {detail && (
          <DetailBody detail={detail} graph={graph} onNavigate={onNavigate} onChanged={changed} />
        )}
      </div>
    </aside>
  );
}

function DetailBody({
  detail,
  graph,
  onNavigate,
  onChanged,
}: {
  detail: EntityDetail;
  graph: KnowledgeGraph;
  onNavigate: (id: string) => void;
  onChanged: () => void;
}) {
  const outgoing = detail.facts.filter((f) => f.direction === "out");
  const incoming = detail.facts.filter((f) => f.direction === "in");
  const isProject = detail.kind === "project";
  const review = detail.facts.filter((f) => f.needs_review).length;

  return (
    <div className="space-y-5 p-4">
      {(detail.names.length > 1 || detail.aliases.length > 0 || detail.projects.length > 0) && (
        <dl className="space-y-2 text-xs">
          {detail.names.length > 1 && (
            <Row term="Aparece como">
              <span className="text-text-muted">{detail.names.join(" · ")}</span>
            </Row>
          )}
          {detail.aliases.length > 0 && (
            <Row term="Fusionado">
              <span className="flex flex-wrap gap-1">
                {detail.aliases.map((a) => (
                  <AliasChip key={a} alias={a} onChanged={onChanged} />
                ))}
              </span>
            </Row>
          )}
          {!isProject && detail.projects.length > 0 && (
            <Row term="Proyectos">
              <span className="text-text-muted">{detail.projects.join(" · ")}</span>
            </Row>
          )}
        </dl>
      )}

      {review > 0 && (
        <p className="rounded-md bg-warning/10 px-3 py-2 text-xs text-warning">
          {review === 1 ? "Un hecho" : `${review} hechos`} con la confianza baja: confírmalos u olvídalos.
        </p>
      )}

      {!isProject && detail.kind !== "user" && (
        <MergeBox detail={detail} graph={graph} onMerged={(into) => { onChanged(); onNavigate(into); }} />
      )}

      <FactList
        title={isProject ? "Lo que se aprendió en este proyecto" : "Lo que se sabe"}
        facts={outgoing}
        showSubject={isProject}
        onNavigate={onNavigate}
        onChanged={onChanged}
      />
      {incoming.length > 0 && (
        <FactList
          title="Lo que la menciona"
          facts={incoming}
          showSubject
          onNavigate={onNavigate}
          onChanged={onChanged}
        />
      )}
      {!isProject && <HistoryList names={[detail.label, ...detail.names, ...detail.aliases]} />}
    </div>
  );
}

const REASON_LABEL: Record<string, string> = {
  replaced: "cambió de valor",
  superseded: "otro hecho lo dejó obsoleto",
};

/**
 * Lo que la memoria creyó y dejó de creer. No se borra: se cierra con el intervalo en que
 * fue verdad. Así se ve qué cambió, cuándo y por qué, en vez de que lo nuevo pise lo viejo
 * sin dejar rastro.
 */
function HistoryList({ names }: { names: string[] }) {
  const [items, setItems] = useState<HistoricFact[]>([]);
  const key = names.join("\u0000");
  useEffect(() => {
    let alive = true;
    api
      .history([...new Set(names)])
      .then((h) => alive && setItems(h))
      .catch(() => alive && setItems([]));
    return () => {
      alive = false;
    };
    // `names` cambia de identidad en cada render; `key` es su contenido.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key]);
  if (items.length === 0) return null;
  return (
    <section aria-label="Lo que dejó de ser verdad">
      <h3 className="mb-2 text-[11px] font-medium uppercase tracking-wide text-text-dim">
        Lo que dejó de ser verdad
      </h3>
      <ul className="space-y-2">
        {items.map((h) => (
          <li key={h.id} className="rounded-md border border-border/60 px-3 py-2 text-xs">
            <p className="text-text-muted">
              <span className="text-text-dim">{h.predicate}</span>{" "}
              <span className="line-through decoration-text-dim/60">{h.object}</span>
            </p>
            <p className="mt-1 text-[11px] text-text-dim">
              del {fmtDate(h.valid_from)} al {fmtDate(h.valid_to)} · {REASON_LABEL[h.reason] ?? h.reason}
            </p>
          </li>
        ))}
      </ul>
    </section>
  );
}

function Row({ term, children }: { term: string; children: React.ReactNode }) {
  return (
    <div className="grid grid-cols-[88px_1fr] gap-2">
      <dt className="text-text-dim">{term}</dt>
      <dd className="min-w-0 break-words">{children}</dd>
    </div>
  );
}

function AliasChip({ alias, onChanged }: { alias: string; onChanged: () => void }) {
  const [busy, setBusy] = useState(false);
  return (
    <span className="inline-flex items-center gap-1 rounded bg-surface-2 px-1.5 py-0.5 text-[11px] text-text-muted">
      {alias}
      <button
        type="button"
        disabled={busy}
        aria-label={`Separar «${alias}»`}
        title="Separar: vuelve a ser una entidad aparte"
        className="text-text-dim hover:text-text"
        onClick={async () => {
          setBusy(true);
          try {
            await api.unmerge(alias);
            onChanged();
          } finally {
            setBusy(false);
          }
        }}
      >
        <X size={11} />
      </button>
    </span>
  );
}

/** «Esto es lo mismo que…»: fusiona esta entidad dentro de otra. Reversible. */
function MergeBox({
  detail,
  graph,
  onMerged,
}: {
  detail: EntityDetail;
  graph: KnowledgeGraph;
  onMerged: (into: string) => void;
}) {
  const [open, setOpen] = useState(false);
  const [target, setTarget] = useState("");
  const [error, setError] = useState<string | null>(null);
  const candidates = useMemo(
    () =>
      graph.nodes
        .filter((n) => (n.kind === "entity" || n.kind === "user") && n.id !== detail.id)
        .sort((a, b) => b.degree - a.degree),
    [graph, detail.id]
  );

  if (!open) {
    return (
      <Button variant="secondary" size="sm" onClick={() => setOpen(true)}>
        <GitMerge /> Es lo mismo que…
      </Button>
    );
  }

  const submit = async () => {
    const t = target.trim();
    if (!t) return;
    const match = candidates.find((c) => displayLabel(c).toLowerCase() === t.toLowerCase());
    setError(null);
    try {
      const into = await api.merge(detail.id, match?.id ?? t);
      onMerged(into);
    } catch (e) {
      setError(friendlyError(e));
    }
  };

  return (
    <div className="space-y-2 rounded-md bg-surface-2 p-3">
      <p className="text-xs text-text-muted">
        «{detail.label}» se dibujará como la entidad que elijas. Los hechos no cambian y se puede deshacer.
      </p>
      <div className="flex gap-2">
        <input
          list="merge-candidates"
          autoFocus
          value={target}
          onChange={(e) => setTarget(e.target.value)}
          onKeyDown={(e) => e.key === "Enter" && submit()}
          placeholder="Nombre de la otra entidad"
          className="min-w-0 flex-1 rounded border border-border bg-surface px-2 py-1 text-xs text-text placeholder-dim focus:border-warm focus:outline-none"
        />
        <datalist id="merge-candidates">
          {candidates.slice(0, 200).map((c) => (
            <option key={c.id} value={displayLabel(c)} />
          ))}
        </datalist>
        <Button size="sm" onClick={submit} disabled={!target.trim()}>
          Fusionar
        </Button>
        <Button variant="text" size="sm" onClick={() => setOpen(false)}>
          Cancelar
        </Button>
      </div>
      {error && <p className="text-xs text-danger">{error}</p>}
    </div>
  );
}

function FactList({
  title,
  facts,
  showSubject,
  onNavigate,
  onChanged,
}: {
  title: string;
  facts: EntityFact[];
  showSubject: boolean;
  onNavigate: (id: string) => void;
  onChanged: () => void;
}) {
  if (facts.length === 0) return null;
  return (
    <section className="space-y-2">
      <h3 className="text-[11px] font-semibold uppercase tracking-wide text-text-dim">
        {title} <span className="font-normal">({facts.length})</span>
      </h3>
      <ul className="space-y-1">
        {facts.map((f) => (
          <FactRow key={f.id} fact={f} showSubject={showSubject} onNavigate={onNavigate} onChanged={onChanged} />
        ))}
      </ul>
    </section>
  );
}

function FactRow({
  fact,
  showSubject,
  onNavigate,
  onChanged,
}: {
  fact: EntityFact;
  showSubject: boolean;
  onNavigate: (id: string) => void;
  onChanged: () => void;
}) {
  // Olvidar es irreversible: se pide un segundo clic en vez de un diálogo modal.
  const [arming, setArming] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const act = async (fn: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    try {
      await fn();
      onChanged();
    } catch (e) {
      setError(friendlyError(e));
      setBusy(false);
    }
  };

  const linkTo = fact.other;
  const shown = fact.direction === "out" && !showSubject ? fact.object : fact.subject;
  const p = fact.provenance;

  return (
    <li
      className={cn(
        "group rounded-md px-2 py-1.5 hover:bg-surface-2",
        fact.needs_review && "bg-warning/5"
      )}
    >
      <div className="flex items-start gap-2">
        <div className="min-w-0 flex-1 text-xs leading-relaxed">
          {showSubject && fact.direction === "out" ? (
            <span className="text-text">
              <span className="text-text-muted">{fact.subject}</span>{" "}
              <span className="font-medium text-warm">{fact.predicate}</span>{" "}
              <span className="break-words">{fact.object}</span>
            </span>
          ) : (
            <span className="text-text">
              {fact.direction === "in" &&
                (linkTo ? (
                  <button
                    type="button"
                    className="break-words text-left text-cold hover:underline"
                    onClick={() => onNavigate(linkTo)}
                  >
                    {fact.subject}
                  </button>
                ) : (
                  <span className="text-text-muted">{fact.subject}</span>
                ))}{" "}
              <span className="font-medium text-warm">{fact.predicate}</span>{" "}
              {linkTo && fact.direction === "out" ? (
                <button
                  type="button"
                  className="inline-flex items-center gap-0.5 break-words text-left text-cold hover:underline"
                  onClick={() => onNavigate(linkTo)}
                >
                  {shown} <ArrowRight size={11} />
                </button>
              ) : (
                fact.direction === "out" && <span className="break-words">{shown}</span>
              )}
            </span>
          )}
          <div className="mt-0.5 text-[11px] text-text-dim">
            {p.project ?? "sin proyecto"} · {agentLabel(p.agent)} · {fmtDate(fact.updated_at)} ·{" "}
            <span className={fact.confidence < 0.4 ? "text-warning" : undefined}>
              {Math.round(fact.confidence * 100)}%
            </span>
          </div>
          {error && <div className="mt-1 text-[11px] text-danger">{error}</div>}
        </div>
        <div className={cn("flex shrink-0 gap-0.5", !arming && !fact.needs_review && "opacity-0 group-hover:opacity-100 focus-within:opacity-100")}>
          {fact.needs_review && (
            <Button
              variant="ghost"
              size="icon-xs"
              disabled={busy}
              aria-label="Sigue siendo cierto"
              title="Sigue siendo cierto"
              onClick={() => act(() => api.confirmFact(fact.id))}
            >
              <Check />
            </Button>
          )}
          <Button
            variant={arming ? "destructive" : "ghost"}
            size={arming ? "xs" : "icon-xs"}
            disabled={busy}
            aria-label={arming ? "Confirmar: olvidar este hecho" : "Olvidar este hecho"}
            title={arming ? "Otro clic para olvidarlo" : "Olvidar"}
            onBlur={() => setArming(false)}
            onClick={() => (arming ? act(() => api.forgetFact(fact.id)) : setArming(true))}
          >
            <Trash2 />
            {arming && "Olvidar"}
          </Button>
        </div>
      </div>
    </li>
  );
}

function DocumentBody({
  node,
  graph,
  onNavigate,
}: {
  node: GraphNode;
  graph: KnowledgeGraph;
  onNavigate: (id: string) => void;
}) {
  const linked = graph.edges
    .filter((e) => e.source === node.id || e.target === node.id)
    .map((e) => (e.source === node.id ? e.target : e.source))
    .map((nid) => graph.nodes.find((n) => n.id === nid))
    .filter((n): n is GraphNode => Boolean(n));
  return (
    <div className="space-y-4 p-4 text-xs">
      {node.path && <p className="break-all font-mono text-[11px] text-text-dim">{node.path}</p>}
      <section className="space-y-2">
        <h3 className="text-[11px] font-semibold uppercase tracking-wide text-text-dim">Nombra a</h3>
        {linked.length === 0 ? (
          <p className="text-text-dim">Ninguna entidad conocida.</p>
        ) : (
          <ul className="flex flex-wrap gap-1.5">
            {linked.map((n) => (
              <li key={n.id}>
                <button
                  type="button"
                  className="rounded bg-surface-2 px-2 py-0.5 text-text-muted hover:text-text"
                  onClick={() => onNavigate(n.id)}
                >
                  {displayLabel(n)}
                </button>
              </li>
            ))}
          </ul>
        )}
      </section>
    </div>
  );
}
