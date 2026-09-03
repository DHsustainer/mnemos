import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import {
  Brain,
  ChevronLeft,
  ChevronRight,
  Flame,
  Layers,
  Plus,
  Search,
  Trash2,
} from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { PAGE_INSET_X, PaneHeader } from "@/components/ui/layout";
import { SearchField } from "@/components/ui/search-field";
import { SegmentedControl } from "@/components/ui/segmented-control";
import { EmptyState, ErrorState, Loader } from "@/components/ui/states";
import { friendlyError } from "@/lib/errors";
import Cortex from "./Cortex";

/*
  Memoria: las tres capas, tal como las guarda el motor.

    Hot   episodios crudos de la sesión, caducan
    Warm  hechos destilados (sujeto · predicado · objeto) con confianza
    Cold  memoria central: identidad, preferencias, lo que casi no cambia

  Más dos vistas transversales: Buscar (híbrida, semántica + palabras) y Córtex
  (todas las memorias a la vez, con su calor de uso).
*/

type Layer = "hot" | "warm" | "cold" | "search" | "cortex";
const PAGE_SIZE = 25;

/** Un fact tal como lo serializa `mnemos::Fact` (crates/mnemos/src/types.rs). */
type Fact = {
  id: string;
  subject: string;
  predicate: string;
  object: string;
  confidence: number;
  source_episodes: string[];
  created_at: string;
  updated_at: string;
  source_session?: string | null;
  source_agent: string;
  trust_level: number;
  needs_review: boolean;
};

/** `mnemos::CoreMemory`. */
type CoreMemory = {
  id: string;
  category: string;
  content: string;
  importance: number;
  created_at: string;
  updated_at: string;
  source_session?: string | null;
  source_agent: string;
  trust_level: number;
};

/** `mnemos::Episode`. */
type Episode = {
  id: string;
  session_id: string;
  role: string;
  content: string;
  metadata?: unknown;
  created_at: string;
  expires_at?: string | null;
};

type Page<T> = { items: T[]; total: number; offset: number; limit: number };

type Stats = {
  facts: number;
  core_memories: number;
  episodes: number;
  brain_notes: number;
  vector_items: number;
};

type SemHit = {
  id: string;
  text: string;
  payload: string | null;
  score: number;
};

const LAYER_OPTIONS = [
  { value: "hot", label: "Hot", dot: "hsl(var(--hot))", title: "Episodios recientes de la sesión" },
  { value: "warm", label: "Warm", dot: "hsl(var(--warm))", title: "Hechos consolidados" },
  { value: "cold", label: "Cold", dot: "hsl(var(--cold))", title: "Memoria central" },
  { value: "search", label: "Buscar", title: "Búsqueda híbrida" },
  { value: "cortex", label: "Córtex", title: "Todas las memorias, con su calor de uso" },
] as const;

function fmtDate(iso?: string): string {
  if (!iso) return "—";
  const d = new Date(iso);
  return isNaN(d.getTime()) ? "—" : d.toLocaleString();
}

/** Barra 0–1 con el color de la capa. */
function Meter({
  value,
  label,
  tone,
}: {
  value: number;
  label: string;
  tone: "warm" | "cold" | "hot";
}) {
  const pct = Math.round(Math.max(0, Math.min(1, value)) * 100);
  return (
    <span className="inline-flex items-center gap-1.5" title={`${label}: ${value.toFixed(2)}`}>
      <span className="text-text-dim">{label}</span>
      <span className="inline-block h-1 w-14 overflow-hidden rounded-full bg-surface-2">
        <span
          className={`block h-full rounded-full ${
            tone === "warm" ? "bg-warm" : tone === "cold" ? "bg-cold" : "bg-hot"
          }`}
          style={{ width: `${pct}%` }}
        />
      </span>
    </span>
  );
}

/** Olvidar en dos pasos, sin diálogo nativo. */
function ForgetButton({ onConfirm }: { onConfirm: () => void }) {
  const [arming, setArming] = useState(false);
  useEffect(() => {
    if (!arming) return;
    const t = setTimeout(() => setArming(false), 2500);
    return () => clearTimeout(t);
  }, [arming]);
  return (
    <Button
      variant={arming ? "destructive" : "ghost"}
      size="xs"
      onClick={() => (arming ? onConfirm() : setArming(true))}
      title={arming ? "Click otra vez para confirmar" : "Olvidar esta memoria"}
    >
      <Trash2 />
      {arming ? "¿Seguro?" : "Olvidar"}
    </Button>
  );
}

function Provenance({
  agent,
  updated,
  id,
}: {
  agent?: string;
  updated?: string;
  id: string;
}) {
  return (
    <>
      <span title={id}>de {agent || "?"}</span>
      <span>{fmtDate(updated)}</span>
    </>
  );
}

function FactCard({ fact, onForget }: { fact: Fact; onForget: () => void }) {
  return (
    <article className="space-y-2 rounded-lg border border-border bg-surface p-3 text-sm animate-rise">
      <div className="flex items-start justify-between gap-3">
        <p className="min-w-0 leading-relaxed">
          <span className="text-cold">{fact.subject}</span>{" "}
          <span className="italic text-text-muted">{fact.predicate}</span>{" "}
          <span className="text-text">{fact.object}</span>
        </p>
        <div className="flex shrink-0 items-center gap-1.5">
          {fact.needs_review && <Badge variant="warning">revisar</Badge>}
          <ForgetButton onConfirm={onForget} />
        </div>
      </div>
      <div className="flex flex-wrap items-center gap-x-4 gap-y-1 text-[11px] text-text-dim">
        <Meter value={fact.confidence ?? 0} label="confianza" tone="warm" />
        {typeof fact.trust_level === "number" && (
          <Meter value={fact.trust_level} label="fiabilidad" tone="cold" />
        )}
        <Provenance agent={fact.source_agent} updated={fact.updated_at} id={fact.id} />
      </div>
    </article>
  );
}

function CoreCard({ core, onForget }: { core: CoreMemory; onForget: () => void }) {
  return (
    <article className="space-y-2 rounded-lg border border-border bg-surface p-3 text-sm animate-rise">
      <div className="flex items-start justify-between gap-3">
        <div className="min-w-0 space-y-1">
          <Badge variant="cold">{core.category}</Badge>
          <p className="whitespace-pre-wrap break-words leading-relaxed text-text">
            {core.content}
          </p>
        </div>
        <ForgetButton onConfirm={onForget} />
      </div>
      <div className="flex flex-wrap items-center gap-x-4 gap-y-1 text-[11px] text-text-dim">
        <Meter value={core.importance ?? 0} label="importancia" tone="cold" />
        <Provenance agent={core.source_agent} updated={core.updated_at} id={core.id} />
      </div>
    </article>
  );
}

function EpisodeCard({ ep }: { ep: Episode }) {
  const role = typeof ep.role === "string" ? ep.role : JSON.stringify(ep.role);
  return (
    <article className="space-y-1.5 rounded-lg border border-border bg-surface p-3 text-sm animate-rise">
      <div className="flex flex-wrap items-center gap-2 text-[11px] text-text-dim">
        <Badge variant={role === "user" ? "cold" : role === "assistant" ? "warm" : "neutral"}>
          {role}
        </Badge>
        <span>{fmtDate(ep.created_at)}</span>
        {ep.expires_at && <span>caduca {fmtDate(ep.expires_at)}</span>}
      </div>
      <p className="whitespace-pre-wrap break-words leading-relaxed text-text">{ep.content}</p>
    </article>
  );
}

function HitCard({ hit, kind }: { hit: SemHit; kind: "fact" | "core" }) {
  return (
    <article className="space-y-1.5 rounded-lg border border-border bg-surface p-3 text-sm animate-rise">
      <div className="flex items-start justify-between gap-3">
        <div className="min-w-0 space-y-1">
          <Badge variant={kind === "fact" ? "warm" : "cold"}>
            {kind === "fact" ? "hecho" : "core"}
          </Badge>
          <p className="whitespace-pre-wrap break-words leading-relaxed text-text">{hit.text}</p>
        </div>
        <span
          className="shrink-0 font-mono text-[11px] text-text-dim"
          title="Puntuación de fusión RRF (semántica + palabras)"
        >
          {hit.score.toFixed(4)}
        </span>
      </div>
    </article>
  );
}

export default function MemoryPane({ session }: { session: string }) {
  const [layer, setLayer] = useState<Layer>("cold");
  const [page, setPage] = useState<Page<Fact | CoreMemory | Episode>>({
    items: [],
    total: 0,
    offset: 0,
    limit: PAGE_SIZE,
  });
  const [loading, setLoading] = useState(false);
  const [hits, setHits] = useState<{ kind: "fact" | "core"; hit: SemHit }[]>([]);
  const [searched, setSearched] = useState(false);
  const [offset, setOffset] = useState(0);
  const [query, setQuery] = useState("");
  const [stats, setStats] = useState<Stats | null>(null);
  const [consolidating, setConsolidating] = useState(false);
  const [remember, setRemember] = useState({ category: "preferences", content: "", importance: 0.7 });
  const [error, setError] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);
  // Ids que devolvió el último recall: el córtex los hace destellar. Se guarda el array
  // aunque se repitan los mismos ids, para que dos búsquedas iguales seguidas destellen
  // dos veces (una identidad nueva de array es lo que dispara el efecto).
  const [recalled, setRecalled] = useState<string[]>([]);

  async function loadStats() {
    try {
      setStats(await invoke<Stats>("memory_stats"));
    } catch {
      /* las cifras son decoración; el panel funciona sin ellas */
    }
  }

  async function refresh(off = offset) {
    setError(null);
    setLoading(true);
    try {
      if (layer === "hot") {
        setPage(await invoke<Page<Episode>>("recent_memory", { session, limit: PAGE_SIZE, offset: off }));
      } else if (layer === "warm") {
        setPage(await invoke<Page<Fact>>("list_facts", { limit: PAGE_SIZE, offset: off }));
      } else if (layer === "cold") {
        setPage(await invoke<Page<CoreMemory>>("list_core", { limit: PAGE_SIZE, offset: off }));
      } else if (layer === "search") {
        if (!query.trim()) return;
        const r = await invoke<{ facts: SemHit[]; core: SemHit[] }>("search_memory", {
          query,
          limit: 25,
        });
        const merged = [
          ...r.facts.map((hit) => ({ kind: "fact" as const, hit })),
          ...r.core.map((hit) => ({ kind: "core" as const, hit })),
        ].sort((a, b) => b.hit.score - a.hit.score);
        setHits(merged);
        setSearched(true);
        setRecalled(merged.map((m) => m.hit.id));
      }
      loadStats();
    } catch (e) {
      setError(friendlyError(e));
    } finally {
      setLoading(false);
    }
  }

  useEffect(() => {
    setOffset(0);
    if (layer !== "search" && layer !== "cortex") refresh(0);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [layer, session]);

  useEffect(() => {
    loadStats();
  }, []);

  async function saveCore() {
    if (!remember.content.trim()) return;
    try {
      await invoke("remember", {
        category: remember.category.trim() || "general",
        content: remember.content,
        importance: remember.importance,
      });
      setRemember({ ...remember, content: "" });
      setNote("Guardado en la memoria central.");
      setLayer("cold");
      setOffset(0);
      refresh(0);
    } catch (e) {
      setError(friendlyError(e));
    }
  }

  async function forget(kind: "fact" | "core", id: string) {
    try {
      await invoke(kind === "fact" ? "forget_fact" : "forget_core", { id });
      refresh();
    } catch (e) {
      setError(friendlyError(e));
    }
  }

  async function consolidate() {
    setConsolidating(true);
    setError(null);
    setNote(null);
    try {
      const r = await invoke<Record<string, unknown>>("consolidate_now");
      const parts = Object.entries(r)
        .filter(([, v]) => typeof v === "number" || typeof v === "string")
        .map(([k, v]) => `${k.replace(/_/g, " ")}: ${v}`);
      setNote(`Consolidado — ${parts.join(" · ") || "sin cambios"}`);
      refresh();
    } catch (e) {
      setError(friendlyError(e));
    } finally {
      setConsolidating(false);
    }
  }

  function changePage(delta: number) {
    const next = Math.max(0, Math.min(page.total - 1, offset + delta * PAGE_SIZE));
    setOffset(next);
    refresh(next);
  }

  const paged = layer === "hot" || layer === "warm" || layer === "cold";

  return (
    <div className="flex h-full flex-col">
      <PaneHeader title="Memoria" subtitle="Hot → Warm → Cold: lo vivido, lo aprendido, lo que eres">
        <SegmentedControl value={layer} onChange={setLayer} size="sm" options={LAYER_OPTIONS} />
        <div className="ml-auto flex items-center gap-2">
          {stats && (
            <span className="hidden text-xs text-text-dim lg:inline">
              <span className="text-text-muted">{stats.episodes}</span> episodios ·{" "}
              <span className="text-text-muted">{stats.facts}</span> hechos ·{" "}
              <span className="text-text-muted">{stats.core_memories}</span> core ·{" "}
              <span className="text-text-muted">{stats.vector_items}</span> vectores
            </span>
          )}
          <Button
            variant="secondary"
            size="sm"
            onClick={consolidate}
            disabled={consolidating}
            title="Un ciclo de consolidación Hot → Warm ahora mismo"
          >
            <Flame />
            {consolidating ? "Consolidando…" : "Consolidar"}
          </Button>
        </div>
      </PaneHeader>

      {layer === "search" && (
        <div className={`border-b border-border py-2.5 ${PAGE_INSET_X}`}>
         <div className="mx-auto flex max-w-3xl items-center gap-3">
          <SearchField
            value={query}
            onChange={setQuery}
            onEnter={() => refresh()}
            placeholder="Búsqueda híbrida: semántica + palabras, también entre idiomas…"
            autoFocus
          />
          <Button size="sm" onClick={() => refresh()} disabled={!query.trim() || loading}>
            <Search />
            Buscar
          </Button>
         </div>
        </div>
      )}

      {layer === "cold" && (
        <form
          className={`border-b border-border py-2.5 ${PAGE_INSET_X}`}
          onSubmit={(e) => {
            e.preventDefault();
            saveCore();
          }}
        >
         <div className="mx-auto flex max-w-3xl flex-wrap items-end gap-2">
          <label className="block w-36 space-y-1">
            <span className="block text-[11px] font-medium text-text-muted">Categoría</span>
            <Input
              value={remember.category}
              onChange={(e) => setRemember({ ...remember, category: e.target.value })}
              className="h-8 text-xs"
            />
          </label>
          <label className="block w-24 space-y-1">
            <span className="block text-[11px] font-medium text-text-muted">Importancia</span>
            <Input
              type="number"
              step={0.05}
              min={0}
              max={1}
              value={remember.importance}
              onChange={(e) =>
                setRemember({ ...remember, importance: parseFloat(e.target.value) || 0 })
              }
              className="h-8 text-xs"
            />
          </label>
          <label className="block min-w-48 flex-1 space-y-1">
            <span className="block text-[11px] font-medium text-text-muted">Recordar</span>
            <Input
              placeholder="Algo que Mnemos debe saber de ti o de tu trabajo…"
              value={remember.content}
              onChange={(e) => setRemember({ ...remember, content: e.target.value })}
              className="h-8 text-xs"
            />
          </label>
          <Button type="submit" size="sm" disabled={!remember.content.trim()}>
            <Plus />
            Guardar
          </Button>
         </div>
        </form>
      )}

      {paged && page.total > PAGE_SIZE && (
        <div className={`flex items-center justify-end gap-2 border-b border-border py-1.5 text-xs text-text-dim ${PAGE_INSET_X}`}>
          <Button variant="ghost" size="icon-xs" onClick={() => changePage(-1)} disabled={offset === 0} aria-label="Página anterior">
            <ChevronLeft />
          </Button>
          <span>
            {offset + 1}–{Math.min(offset + PAGE_SIZE, page.total)} de {page.total}
          </span>
          <Button
            variant="ghost"
            size="icon-xs"
            onClick={() => changePage(1)}
            disabled={offset + PAGE_SIZE >= page.total}
            aria-label="Página siguiente"
          >
            <ChevronRight />
          </Button>
        </div>
      )}

      {layer === "cortex" && (
        <div className="min-h-0 flex-1 overflow-auto">
          <Cortex flashIds={recalled} />
        </div>
      )}

      <div className={`min-h-0 flex-1 overflow-y-auto py-4 ${PAGE_INSET_X} ${layer === "cortex" ? "hidden" : ""}`}>
        <div className="mx-auto max-w-3xl space-y-2">
          {error && <ErrorState title="Memoria" detail={error} />}
          {note && !error && <p className="text-xs text-success">{note}</p>}

          {layer === "search" ? (
            !searched ? (
              <EmptyState
                icon={Search}
                title="Busca en lo que Mnemos recuerda"
                description="Los resultados fusionan similitud semántica y coincidencia de palabras. Funciona entre idiomas: pregunta en español lo que guardaste en inglés."
                className="py-16"
              />
            ) : loading ? (
              <Loader label="Buscando" className="py-12" />
            ) : hits.length === 0 ? (
              <EmptyState icon={Search} title="Sin resultados" description={`Nada parecido a «${query}».`} className="py-16" />
            ) : (
              hits.map(({ kind, hit }) => <HitCard key={`${kind}-${hit.id}`} hit={hit} kind={kind} />)
            )
          ) : loading && page.items.length === 0 ? (
            <Loader label="Cargando" className="py-12" />
          ) : page.items.length === 0 && !error ? (
            <EmptyState
              icon={layer === "hot" ? Flame : layer === "warm" ? Layers : Brain}
              title={
                layer === "hot"
                  ? "Sin episodios en esta sesión"
                  : layer === "warm"
                  ? "Todavía no hay hechos"
                  : "La memoria central está vacía"
              }
              description={
                layer === "hot"
                  ? "Cada mensaje del chat, y cada episodio que registre un agente conectado, aparece aquí hasta que caduca o se consolida."
                  : layer === "warm"
                  ? "Los hechos se destilan de los episodios al consolidar. Chatea un rato o pulsa Consolidar."
                  : "Guarda arriba lo que quieras que Mnemos sepa siempre: quién eres, cómo trabajas, qué prefieres."
              }
              className="py-16"
            />
          ) : layer === "hot" ? (
            page.items.map((ep) => <EpisodeCard key={ep.id} ep={ep as Episode} />)
          ) : layer === "warm" ? (
            page.items.map((f) => (
              <FactCard key={f.id} fact={f as Fact} onForget={() => forget("fact", f.id)} />
            ))
          ) : (
            page.items.map((c) => (
              <CoreCard key={c.id} core={c as CoreMemory} onForget={() => forget("core", c.id)} />
            ))
          )}
        </div>
      </div>
    </div>
  );
}
