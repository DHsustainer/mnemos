import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";

type Layer = "hot" | "warm" | "cold" | "search";
const PAGE_SIZE = 25;

type Page = { items: any[]; total: number; offset: number; limit: number };

export default function MemoryPane({ session }: { session: string }) {
  const [layer, setLayer] = useState<Layer>("hot");
  const [page, setPage] = useState<Page>({ items: [], total: 0, offset: 0, limit: PAGE_SIZE });
  const [searchItems, setSearchItems] = useState<any[]>([]);
  const [offset, setOffset] = useState(0);
  const [query, setQuery] = useState("");
  const [remember, setRemember] = useState({
    category: "preferences",
    content: "",
    importance: 0.7,
  });
  const [error, setError] = useState<string | null>(null);

  async function refresh(off = offset) {
    setError(null);
    try {
      if (layer === "hot") {
        setPage(
          await invoke<Page>("recent_memory", {
            session,
            limit: PAGE_SIZE,
            offset: off,
          })
        );
      } else if (layer === "warm") {
        setPage(
          await invoke<Page>("list_facts", { limit: PAGE_SIZE, offset: off })
        );
      } else if (layer === "cold") {
        setPage(
          await invoke<Page>("list_core", { limit: PAGE_SIZE, offset: off })
        );
      } else if (layer === "search") {
        const r = await invoke<{ facts: any[]; core: any[] }>("search_memory", {
          query,
          limit: 50,
        });
        setSearchItems([
          ...r.facts.map((f) => ({ _kind: "fact", ...f })),
          ...r.core.map((c) => ({ _kind: "core", ...c })),
        ]);
      }
    } catch (e) {
      setError(String(e));
    }
  }

  useEffect(() => {
    setOffset(0);
    refresh(0);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [layer, session]);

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
      setError(String(e));
    }
  }

  function changePage(delta: number) {
    if (layer === "search") return;
    const next = Math.max(0, Math.min(page.total - 1, offset + delta * PAGE_SIZE));
    setOffset(next);
    refresh(next);
  }

  const items = layer === "search" ? searchItems : page.items;

  return (
    <div className="h-full flex flex-col">
      <div className="border-b border-border p-3 flex gap-2 items-center flex-wrap">
        {(["hot", "warm", "cold", "search"] as Layer[]).map((l) => (
          <button
            key={l}
            onClick={() => setLayer(l)}
            className={`px-3 py-1 rounded-md text-sm ${
              layer === l
                ? "bg-accent text-bg"
                : "bg-panel text-gray-300 border border-border"
            }`}
          >
            {l.toUpperCase()}
          </button>
        ))}
        {layer === "search" && (
          <>
            <input
              className="bg-panel border border-border rounded-md px-2 py-1 text-sm flex-1"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              onKeyDown={(e) => e.key === "Enter" && refresh()}
              placeholder="query"
            />
            <button
              onClick={() => refresh()}
              className="px-3 py-1 rounded-md text-sm bg-accent text-bg"
            >
              Search
            </button>
          </>
        )}
        {layer !== "search" && page.total > PAGE_SIZE && (
          <div className="ml-auto flex items-center gap-2 text-xs text-muted">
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
            <label className="text-xs text-muted">category</label>
            <input
              className="bg-panel border border-border rounded px-2 py-1 text-sm"
              value={remember.category}
              onChange={(e) =>
                setRemember({ ...remember, category: e.target.value })
              }
            />
          </div>
          <div className="flex flex-col">
            <label className="text-xs text-muted">importance</label>
            <input
              type="number"
              step={0.05}
              min={0}
              max={1}
              className="bg-panel border border-border rounded px-2 py-1 text-sm w-24"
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
            className="flex-1 bg-panel border border-border rounded px-2 py-1 text-sm"
            placeholder="content to remember…"
            value={remember.content}
            onChange={(e) =>
              setRemember({ ...remember, content: e.target.value })
            }
            onKeyDown={(e) => e.key === "Enter" && saveCore()}
          />
          <button
            onClick={saveCore}
            className="px-3 py-1 rounded-md bg-accent text-bg text-sm"
          >
            Remember
          </button>
        </div>
      )}

      <div className="flex-1 overflow-auto p-4 space-y-2 font-mono text-xs">
        {error && <div className="text-red-400">{error}</div>}
        {!error && items.length === 0 && (
          <div className="text-muted">empty</div>
        )}
        {items.map((it: any, i) => (
          <div key={i} className="border border-border rounded-md p-2 bg-panel">
            <pre className="whitespace-pre-wrap">
              {JSON.stringify(it, null, 2)}
            </pre>
          </div>
        ))}
      </div>
    </div>
  );
}
