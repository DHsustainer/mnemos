import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { ChevronDown, Crosshair, FileText, Network, RotateCcw, X } from "lucide-react";
import { api, displayLabel, type GraphNode, type GraphQuery, type KnowledgeGraph } from "@/lib/api";
import { friendlyError } from "@/lib/errors";
import { Button } from "@/components/ui/button";
import { EmptyState, ErrorState, LoaderPanel } from "@/components/ui/states";
import { SearchField } from "@/components/ui/search-field";
import { cn } from "@/lib/utils";
import GraphCanvas from "./GraphCanvas";
import EntityPanel from "./EntityPanel";
import { rankMatches } from "./search";

/*
  La vista principal: el grafo de lo que Mnemos sabe.

  Tres formas de moverse, de más amplia a más concreta:
  - Filtrar (proyecto, fecha, capa de documentos): cambia qué parte de la memoria se mira.
  - Centrar (doble clic o búsqueda): el grafo pasa a ser una entidad y sus vecinas.
  - Seleccionar (clic): resalta sus conexiones en el lienzo y abre su ficha.
*/

const EMPTY: KnowledgeGraph = {
  nodes: [],
  edges: [],
  stats: { facts: 0, entities: 0, projects: 0, relations: 0, attributes: 0, documents: 0, hidden_nodes: 0, first_fact_at: null, last_fact_at: null },
};

/** Petición de abrir una entidad desde otra vista. `nonce` permite repetir la misma. */
export interface GraphTarget {
  id: string;
  nonce: number;
}

export default function GraphView({ target }: { target?: GraphTarget | null }) {
  const [data, setData] = useState<KnowledgeGraph>(EMPTY);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [selected, setSelected] = useState<string | null>(null);
  const [focus, setFocus] = useState<string | null>(null);
  const [project, setProject] = useState<string>("");
  const [asOf, setAsOf] = useState<string>("");
  const [documents, setDocuments] = useState(false);
  const [search, setSearch] = useState("");
  const [projects, setProjects] = useState<GraphNode[]>([]);
  const [span, setSpan] = useState<{ first: string; last: string } | null>(null);
  const request = useRef(0);

  const query: GraphQuery = useMemo(
    () => ({
      focus,
      project: project || null,
      as_of: asOf || null,
      include_documents: documents,
    }),
    [focus, project, asOf, documents]
  );

  const load = useCallback(async () => {
    const mine = ++request.current;
    setError(null);
    try {
      const g = await api.graph(query);
      if (mine !== request.current) return; // llegó una consulta más nueva
      setData(g);
    } catch (e) {
      if (mine === request.current) setError(friendlyError(e));
    } finally {
      if (mine === request.current) setLoading(false);
    }
  }, [query]);

  useEffect(() => {
    load();
  }, [load]);

  useEffect(() => {
    if (!target) return;
    setFocus(target.id);
    setSelected(target.id);
  }, [target]);

  // Una selección por nombre («API Core») se traduce al id del nodo cuando llega el
  // grafo, para que el lienzo la resalte.
  useEffect(() => {
    if (!selected || data.nodes.some((n) => n.id === selected)) return;
    const s = selected.toLowerCase();
    const hit = data.nodes.find((n) => n.label.toLowerCase() === s || n.names.some((x) => x.toLowerCase() === s));
    if (hit) setSelected(hit.id);
  }, [data, selected]);

  // La lista de proyectos sale del grafo sin filtros, para que no encoja al filtrar.
  useEffect(() => {
    api
      .graph({ limit: 1000 })
      .then((g) => {
        setProjects(g.nodes.filter((n) => n.kind === "project").sort((a, b) => b.fact_count - a.fact_count));
        if (g.stats.first_fact_at && g.stats.last_fact_at) {
          setSpan({ first: g.stats.first_fact_at, last: g.stats.last_fact_at });
        }
      })
      .catch(() => setProjects([]));
  }, []);

  const navigate = useCallback(
    (id: string) => {
      if (data.nodes.some((n) => n.id === id)) {
        setSelected(id);
      } else {
        // No está a la vista: se centra el grafo en ella.
        setFocus(id);
        setSelected(id);
      }
    },
    [data]
  );

  const matches = useMemo(() => rankMatches(data.nodes, search), [search, data]);

  const runSearch = () => {
    const q = search.trim();
    if (!q) return;
    if (matches[0]) {
      navigate(matches[0].id);
    } else {
      // Fuera de lo visible: el backend resuelve nombres y alias.
      setFocus(q);
      setSelected(null);
    }
    setSearch("");
  };

  const focusNode = focus ? data.nodes.find((n) => n.id === focus || n.label.toLowerCase() === focus.toLowerCase()) : null;
  const filtered = Boolean(focus || project || asOf);
  const st = data.stats;

  return (
    <div className="flex h-full">
      <div className="relative flex min-w-0 flex-1 flex-col">
        <div className="flex shrink-0 flex-wrap items-center gap-3 border-b border-border px-4 py-2.5">
          <div className="relative w-64">
            <SearchField
              value={search}
              onChange={setSearch}
              onEnter={runSearch}
              placeholder="Buscar entidad o proyecto…"
            />
            {matches.length > 0 && (
              <ul className="absolute left-0 right-0 top-full z-20 mt-1 overflow-hidden rounded-md border border-border bg-surface py-1 shadow-lg">
                {matches.map((n) => (
                  <li key={n.id}>
                    <button
                      type="button"
                      className="flex w-full items-center justify-between gap-2 px-3 py-1.5 text-left text-xs text-text hover:bg-surface-2"
                      onClick={() => {
                        navigate(n.id);
                        setSearch("");
                      }}
                    >
                      <span className="truncate">{displayLabel(n)}</span>
                      <span className="shrink-0 text-[11px] text-text-dim">{n.degree}</span>
                    </button>
                  </li>
                ))}
              </ul>
            )}
          </div>

          {/* `appearance-none`: el <select> nativo de WebKitGTK ignora el fondo y salía
              blanco con texto claro encima. */}
          <div className="relative">
            <select
              aria-label="Proyecto"
              value={project}
              onChange={(e) => {
                setProject(e.target.value);
                setSelected(null);
              }}
              className="max-w-52 appearance-none rounded border border-border bg-surface py-1 pl-2 pr-7 text-xs text-text [color-scheme:dark] focus:border-warm focus:outline-none"
            >
              <option value="">Todos los proyectos</option>
              {projects.map((p) => (
                <option key={p.id} value={p.id}>
                  {p.label}
                </option>
              ))}
            </select>
            <ChevronDown
              size={13}
              className="pointer-events-none absolute right-2 top-1/2 -translate-y-1/2 text-text-dim"
            />
          </div>

          {span && <Timeline first={span.first} last={span.last} value={asOf} onCommit={setAsOf} />}

          <Button
            variant={documents ? "secondary" : "ghost"}
            size="sm"
            aria-pressed={documents}
            onClick={() => setDocuments((d) => !d)}
            title="Añade los documentos del segundo cerebro y las entidades que nombran"
          >
            <FileText /> Documentos
          </Button>

          {filtered && (
            <Button
              variant="text"
              size="sm"
              onClick={() => {
                setFocus(null);
                setProject("");
                setAsOf("");
                setSelected(null);
              }}
            >
              <RotateCcw /> Ver todo
            </Button>
          )}

        </div>

        {focus && (
          <div className="absolute left-4 top-14 z-10 flex items-center gap-2 rounded-full bg-surface-2 py-1 pl-3 pr-1 text-xs text-text-muted shadow">
            <Crosshair size={12} />
            Centrado en <span className="font-medium text-text">{focusNode ? displayLabel(focusNode) : focus}</span>
            <button
              type="button"
              aria-label="Quitar el centrado"
              className="rounded-full p-1 hover:bg-surface-3"
              onClick={() => setFocus(null)}
            >
              <X size={12} />
            </button>
          </div>
        )}

        <div className="relative flex-1">
          {loading && <LoaderPanel label="Construyendo el grafo" />}
          {error && (
            <div className="p-6">
              <ErrorState
                title="No se pudo construir el grafo"
                detail={error}
                action={
                  <Button variant="textStrong" size="sm" onClick={load}>
                    Reintentar
                  </Button>
                }
              />
            </div>
          )}
          {!loading && !error && data.nodes.length === 0 && (
            <EmptyState
              icon={Network}
              title={filtered ? "Nada con estos filtros" : "Todavía no hay conexiones"}
              description={
                filtered
                  ? "Prueba otro proyecto u otra fecha, o quita el centrado."
                  : "El grafo se llena solo según tus agentes conversan y Mnemos destila hechos. Conecta uno en Fuentes."
              }
            />
          )}
          <div className={cn("absolute inset-0", (loading || error || data.nodes.length === 0) && "invisible")}>
            <GraphCanvas
              data={data}
              selected={selected}
              onSelect={setSelected}
              onFocus={(id) => {
                setFocus(id);
                setSelected(id);
              }}
            />
          </div>
          <Legend />
          <div className="pointer-events-none absolute bottom-3 right-4 rounded-md bg-bg/70 px-2.5 py-1.5 text-[11px] text-text-dim backdrop-blur">
            {st.entities} entidades · {st.relations} relaciones · {st.projects} proyectos
            {st.hidden_nodes > 0 && ` · ${st.hidden_nodes} fuera de vista`}
          </div>
        </div>
      </div>

      {selected && (
        <EntityPanel
          id={selected}
          graph={data}
          onNavigate={navigate}
          onClose={() => setSelected(null)}
          onChanged={load}
        />
      )}
    </div>
  );
}

const DAY = 86_400_000;

/**
 * «Qué sabía Mnemos en esta fecha»: una línea entre el primer hecho aprendido y hoy.
 * Al final del todo no hay filtro. Mientras se arrastra solo cambia la etiqueta; la
 * consulta sale al soltar, para no reconstruir el grafo veinte veces por segundo.
 */
function Timeline({
  first,
  last,
  value,
  onCommit,
}: {
  first: string;
  last: string;
  value: string;
  onCommit: (iso: string) => void;
}) {
  const start = new Date(first).setHours(0, 0, 0, 0);
  const end = Math.max(new Date(last).getTime(), Date.now());
  const days = Math.max(1, Math.ceil((end - start) / DAY));
  const fromValue = value ? Math.min(days, Math.round((new Date(value).getTime() - start) / DAY)) : days;
  const [draft, setDraft] = useState(fromValue);
  useEffect(() => setDraft(fromValue), [fromValue]);

  const commit = () => {
    // Fin del día elegido: «qué sabía el 1 de septiembre» incluye lo de ese día.
    onCommit(draft >= days ? "" : new Date(start + draft * DAY + DAY - 1).toISOString());
  };
  const label =
    draft >= days
      ? "hoy"
      : new Date(start + draft * DAY).toLocaleDateString("es", { day: "numeric", month: "short", year: "numeric" });

  return (
    <label className="flex items-center gap-2 text-xs text-text-muted">
      <span className="whitespace-nowrap">
        Sabido hasta <span className={draft < days ? "font-medium text-warm" : "text-text"}>{label}</span>
      </span>
      <input
        type="range"
        min={0}
        max={days}
        value={draft}
        aria-label="Qué sabía Mnemos en esta fecha"
        onChange={(e) => setDraft(Number(e.target.value))}
        onPointerUp={commit}
        onKeyUp={commit}
        className="w-36 accent-[hsl(var(--warm))]"
      />
    </label>
  );
}

function Legend() {
  const items = [
    { label: "Tú", cls: "bg-cold" },
    { label: "Entidad", cls: "bg-warm" },
    { label: "Proyecto", cls: "bg-hot" },
    { label: "Documento", cls: "bg-text-dim" },
  ];
  return (
    <div className="pointer-events-none absolute bottom-3 left-4 flex items-center gap-3 rounded-md bg-bg/70 px-2.5 py-1.5 text-[11px] text-text-dim backdrop-blur">
      {items.map((i) => (
        <span key={i.label} className="flex items-center gap-1.5">
          <span className={cn("size-2 rounded-full", i.cls)} />
          {i.label}
        </span>
      ))}
      <span className="text-text-dim/80">· clic: ficha · doble clic: centrar</span>
    </div>
  );
}
