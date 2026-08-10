import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { friendlyError } from "@/lib/errors";
import Cortex from "./Cortex";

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

function fmtDate(iso?: string): string {
  if (!iso) return "—";
  const d = new Date(iso);
  return isNaN(d.getTime()) ? "—" : d.toLocaleString();
}

function Meter({ value, label }: { value: number; label: string }) {
  const pct = Math.round(Math.max(0, Math.min(1, value)) * 100);
  return (
    <span className="inline-flex items-center gap-1" title={`${label}: ${value.toFixed(2)}`}>
      <span className="text-text-muted">{label}</span>
      <span className="w-16 h-1.5 bg-surface-2 rounded-full overflow-hidden inline-block">
        <span
          className="block h-full bg-cold rounded-full"
          style={{ width: `${pct}%` }}
        />
      </span>
    </span>
  );
}

function DeleteButton({ onClick }: { onClick: () => void }) {
  const [arming, setArming] = useState(false);
  useEffect(() => {
    if (!arming) return;
    const t = setTimeout(() => setArming(false), 2500);
    return () => clearTimeout(t);
  }, [arming]);
  return (
    <button
      onClick={() => (arming ? onClick() : setArming(true))}
      className={`text-xs px-2 py-0.5 rounded border ${
        arming
          ? "border-danger text-danger"
          : "border-border text-text-muted hover:text-danger"
      }`}
    >
      {arming ? "confirm" : "forget"}
    </button>
  );
}

function FactCard({ fact, onForget }: { fact: Fact; onForget?: () => void }) {
  return (
    <div className="border border-border rounded-md p-3 bg-surface text-sm">
      <div className="flex items-start justify-between gap-2">
        <div className="min-w-0">
          <span className="text-cold">{fact.subject}</span>{" "}
          <span className="text-text-muted italic">{fact.predicate}</span>{" "}
          <span className="text-text">{fact.object}</span>
        </div>
        {onForget && <DeleteButton onClick={onForget} />}
      </div>
      <div className="mt-2 flex flex-wrap gap-x-4 gap-y-1 text-xs text-text-muted items-center">
        <Meter value={fact.confidence ?? 0} label="confidence" />
        {typeof fact.trust_level === "number" && (
          <Meter value={fact.trust_level} label="trust" />
        )}
        <span title={fact.id}>src: {fact.source_agent || "?"}</span>
        <span>updated {fmtDate(fact.updated_at)}</span>
      </div>
    </div>
  );
}

function CoreCard({ core, onForget }: { core: CoreMemory; onForget?: () => void }) {
  return (
    <div className="border border-border rounded-md p-3 bg-surface text-sm">
      <div className="flex items-start justify-between gap-2">
        <div className="min-w-0">
          <span className="inline-block text-xs px-1.5 py-0.5 rounded bg-surface-2 text-cold mr-2 align-middle">
            {core.category}
          </span>
          <span className="text-text whitespace-pre-wrap">{core.content}</span>
        </div>
        {onForget && <DeleteButton onClick={onForget} />}
      </div>
      <div className="mt-2 flex flex-wrap gap-x-4 gap-y-1 text-xs text-text-muted items-center">
        <Meter value={core.importance ?? 0} label="importance" />
        <span title={core.id}>src: {core.source_agent || "?"}</span>
        <span>updated {fmtDate(core.updated_at)}</span>
      </div>
    </div>
  );
}

function EpisodeCard({ ep }: { ep: Episode }) {
  const role = typeof ep.role === "string" ? ep.role : JSON.stringify(ep.role);
  return (
    <div className="border border-border rounded-md p-3 bg-surface text-sm">
      <div className="flex items-center gap-2 text-xs text-text-muted mb-1">
        <span
          className={`px-1.5 py-0.5 rounded ${
            role === "user" ? "bg-cold/20 text-cold" : "bg-surface-2 text-text-muted"
          }`}
        >
          {role}
        </span>
        <span>{fmtDate(ep.created_at)}</span>
        {ep.expires_at && <span>expires {fmtDate(ep.expires_at)}</span>}
      </div>
      <div className="text-text whitespace-pre-wrap break-words">
        {ep.content}
      </div>
    </div>
  );
}

function HitCard({ hit, kind }: { hit: SemHit; kind: "fact" | "core" }) {
  return (
    <div className="border border-border rounded-md p-3 bg-surface text-sm">
      <div className="flex items-start justify-between gap-2">
        <div className="min-w-0">
          <span
            className={`inline-block text-xs px-1.5 py-0.5 rounded mr-2 align-middle ${
              kind === "fact" ? "bg-surface-2 text-yellow-300" : "bg-surface-2 text-cold"
            }`}
          >
            {kind}
          </span>
          <span className="text-text whitespace-pre-wrap">{hit.text}</span>
        </div>
        <span className="text-xs text-text-muted shrink-0" title="RRF fusion score">
          {hit.score.toFixed(4)}
        </span>
      </div>
    </div>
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
  const [hits, setHits] = useState<{ kind: "fact" | "core"; hit: SemHit }[]>([]);
  const [searched, setSearched] = useState(false);
  const [offset, setOffset] = useState(0);
  const [query, setQuery] = useState("");
  const [stats, setStats] = useState<Stats | null>(null);
  const [consolidating, setConsolidating] = useState(false);
  const [remember, setRemember] = useState({
    category: "preferences",
    content: "",
    importance: 0.7,
  });
  const [error, setError] = useState<string | null>(null);
  const [statusNote, setStatusNote] = useState<string | null>(null);
  // Ids que devolvió el último recall: el córtex los hace destellar. Se guarda el array
  // aunque se repitan los mismos ids, para que dos búsquedas iguales seguidas destellen
  // dos veces (una identidad nueva de array es lo que dispara el efecto).
  const [recalled, setRecalled] = useState<string[]>([]);

  async function loadStats() {
    try {
      setStats(await invoke<Stats>("memory_stats"));
    } catch {
      /* stats are decoration; the pane works without them */
    }
  }

  async function refresh(off = offset) {
    setError(null);
    try {
      if (layer === "hot") {
        setPage(
          await invoke<Page<Episode>>("recent_memory", {
            session,
            limit: PAGE_SIZE,
            offset: off,
          })
        );
      } else if (layer === "warm") {
        setPage(
          await invoke<Page<Fact>>("list_facts", { limit: PAGE_SIZE, offset: off })
        );
      } else if (layer === "cold") {
        setPage(
          await invoke<Page<CoreMemory>>("list_core", { limit: PAGE_SIZE, offset: off })
        );
      } else if (layer === "search") {
        if (!query.trim()) return;
        const r = await invoke<{ facts: SemHit[]; core: SemHit[] }>(
          "search_memory",
          { query, limit: 25 }
        );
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
        category: remember.category,
        content: remember.content,
        importance: remember.importance,
      });
      setRemember({ ...remember, content: "" });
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
    try {
      const report = await invoke<Record<string, unknown>>("consolidate_now");
      setStatusNote(`consolidated: ${JSON.stringify(report)}`.slice(0, 200));
      refresh();
    } catch (e) {
      setError(friendlyError(e));
    } finally {
      setConsolidating(false);
    }
  }

  function changePage(delta: number) {
    if (layer === "search") return;
    const next = Math.max(0, Math.min(page.total - 1, offset + delta * PAGE_SIZE));
    setOffset(next);
    refresh(next);
  }

  return (
    <div className="h-full flex flex-col">
      {stats && (
        <div className="border-b border-border px-4 py-2 flex gap-4 text-xs text-text-muted items-center flex-wrap">
          <span>
            <span className="text-text">{stats.episodes}</span> episodes
          </span>
          <span>
            <span className="text-text">{stats.facts}</span> facts
          </span>
          <span>
            <span className="text-text">{stats.core_memories}</span> core
          </span>
          <span>
            <span className="text-text">{stats.brain_notes}</span> notes
          </span>
          <span>
            <span className="text-text">{stats.vector_items}</span> vectors
          </span>
          <button
            onClick={consolidate}
            disabled={consolidating}
            className="ml-auto px-2 py-0.5 rounded border border-border hover:border-cold disabled:opacity-40"
            title="Run one Hot → Warm consolidation cycle now"
          >
            {consolidating ? "consolidating…" : "consolidate now"}
          </button>
        </div>
      )}

      <div className="border-b border-border p-3 flex gap-2 items-center flex-wrap">
        {(["hot", "warm", "cold", "search", "cortex"] as Layer[]).map((l) => (
          <button
            key={l}
            onClick={() => setLayer(l)}
            className={`px-3 py-1 rounded-md text-sm ${
              layer === l
                ? "bg-cold text-bg"
                : "bg-surface text-text-muted border border-border"
            }`}
          >
            {l.toUpperCase()}
          </button>
        ))}
        {layer === "search" && (
          <>
            <input
              className="bg-surface border border-border rounded-md px-2 py-1 text-sm flex-1"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              onKeyDown={(e) => e.key === "Enter" && refresh()}
              placeholder="hybrid search (semantic + keyword)…"
              autoFocus
            />
            <button
              onClick={() => refresh()}
              className="px-3 py-1 rounded-md text-sm bg-cold text-bg"
            >
              Search
            </button>
          </>
        )}
        {layer !== "search" && layer !== "cortex" && page.total > PAGE_SIZE && (
          <div className="ml-auto flex items-center gap-2 text-xs text-text-muted">
            <button
              onClick={() => changePage(-1)}
              disabled={offset === 0}
              className="px-2 py-1 rounded border border-border disabled:opacity-40"
            >
              ‹
            </button>
            <span>
              {offset + 1}–{Math.min(offset + PAGE_SIZE, page.total)} of {page.total}
            </span>
            <button
              onClick={() => changePage(1)}
              disabled={offset + PAGE_SIZE >= page.total}
              className="px-2 py-1 rounded border border-border disabled:opacity-40"
            >
              ›
            </button>
          </div>
        )}
      </div>

      {layer === "cold" && (
        <div className="border-b border-border p-3 flex gap-2 flex-wrap items-end">
          <div className="flex flex-col">
            <label className="text-xs text-text-muted">category</label>
            <input
              className="bg-surface border border-border rounded px-2 py-1 text-sm"
              value={remember.category}
              onChange={(e) =>
                setRemember({ ...remember, category: e.target.value })
              }
            />
          </div>
          <div className="flex flex-col">
            <label className="text-xs text-text-muted">importance</label>
            <input
              type="number"
              step={0.05}
              min={0}
              max={1}
              className="bg-surface border border-border rounded px-2 py-1 text-sm w-24"
              value={remember.importance}
              onChange={(e) =>
                setRemember({
                  ...remember,
                  importance: parseFloat(e.target.value) || 0,
                })
              }
            />
          </div>
          <input
            className="flex-1 bg-surface border border-border rounded px-2 py-1 text-sm"
            placeholder="content to remember…"
            value={remember.content}
            onChange={(e) =>
              setRemember({ ...remember, content: e.target.value })
            }
            onKeyDown={(e) => e.key === "Enter" && saveCore()}
          />
          <button
            onClick={saveCore}
            className="px-3 py-1 rounded-md bg-cold text-bg text-sm"
          >
            Remember
          </button>
        </div>
      )}

      {layer === "cortex" && (
        <div className="flex-1 overflow-auto">
          <Cortex flashIds={recalled} />
        </div>
      )}

      <div
        className={`flex-1 overflow-auto p-4 space-y-2 ${
          layer === "cortex" ? "hidden" : ""
        }`}
      >
        {error && <div className="text-danger text-sm">{error}</div>}
        {statusNote && !error && (
          <div className="text-xs text-text-muted border border-border rounded px-2 py-1 bg-surface">
            {statusNote}
          </div>
        )}

        {layer === "search" ? (
          !searched ? (
            <div className="text-text-muted text-sm">
              Type a query — results fuse semantic (cosine) and keyword (FTS)
              rankings via RRF. Works cross-language (ES ↔ EN).
            </div>
          ) : hits.length === 0 ? (
            <div className="text-text-muted text-sm">no results</div>
          ) : (
            hits.map(({ kind, hit }) => (
              <HitCard key={`${kind}-${hit.id}`} hit={hit} kind={kind} />
            ))
          )
        ) : page.items.length === 0 && !error ? (
          <div className="text-text-muted text-sm">empty</div>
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
  );
}
