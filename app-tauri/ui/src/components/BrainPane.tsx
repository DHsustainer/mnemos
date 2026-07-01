import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import {
  Network,
  CheckSquare,
  Plus,
  Search,
  X,
  Trash2,
  Edit3,
  Tag,
  Link2,
  ZoomIn,
  ZoomOut,
  Maximize2,
} from "lucide-react";

// ── Types ─────────────────────────────────────────────────────────────────────

interface Note {
  id: string;
  title: string;
  content: string;
  tags: string[];
  created_at: string;
}

interface Edge {
  id: string;
  from_id: string;
  to_id: string;
  relation: string;
}

interface Task {
  id: string;
  title: string;
  status: string;
  priority: number;
  created_at: string;
}

interface GraphNode extends Note {
  x?: number;
  y?: number;
  vx?: number;
  vy?: number;
  color?: string;
  val?: number;
}

interface GraphLink {
  id: string;
  source: string | GraphNode;
  target: string | GraphNode;
  relation: string;
}

interface GraphData {
  nodes: GraphNode[];
  links: GraphLink[];
}

// ── Constants ─────────────────────────────────────────────────────────────────

const TAG_COLORS = [
  "#7c3aed", "#0ea5e9", "#10b981", "#f59e0b",
  "#ef4444", "#ec4899", "#8b5cf6", "#06b6d4",
];

const BG_COLOR = "#0b0e14";

function tagColor(tags: string[]): string {
  if (!tags.length) return "#7c3aed";
  let hash = 0;
  for (const c of tags[0]) hash = (hash * 31 + c.charCodeAt(0)) & 0xffff;
  return TAG_COLORS[hash % TAG_COLORS.length];
}

// ── Note Modal ────────────────────────────────────────────────────────────────

function NoteModal({
  initial,
  onSave,
  onClose,
}: {
  initial?: Note | null;
  onSave: (title: string, content: string, tags: string[]) => Promise<void>;
  onClose: () => void;
}) {
  const [title, setTitle] = useState(initial?.title ?? "");
  const [content, setContent] = useState(initial?.content ?? "");
  const [tagsRaw, setTagsRaw] = useState((initial?.tags ?? []).join(", "));
  const [saving, setSaving] = useState(false);

  async function handleSave() {
    if (!title.trim()) return;
    setSaving(true);
    await onSave(
      title.trim(),
      content,
      tagsRaw.split(",").map((t) => t.trim()).filter(Boolean)
    );
    setSaving(false);
    onClose();
  }

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 backdrop-blur-sm">
      <div className="bg-[#11151c] border border-[#1f2630] rounded-xl shadow-2xl w-[560px] max-h-[80vh] flex flex-col">
        <div className="flex items-center justify-between px-5 py-4 border-b border-[#1f2630]">
          <span className="text-sm font-semibold text-white">
            {initial ? "Editar nota" : "Nueva nota"}
          </span>
          <button onClick={onClose} className="text-gray-500 hover:text-white transition-colors">
            <X size={16} />
          </button>
        </div>
        <div className="flex-1 overflow-y-auto p-5 space-y-4">
          <div>
            <label className="text-xs text-gray-400 mb-1 block">Título</label>
            <input
              autoFocus
              value={title}
              onChange={(e) => setTitle(e.target.value)}
              onKeyDown={(e) => e.key === "Enter" && handleSave()}
              placeholder="Título de la nota…"
              className="w-full bg-[#0b0e14] border border-[#1f2630] rounded-lg px-3 py-2 text-sm text-white placeholder-gray-600 focus:outline-none focus:border-violet-500"
            />
          </div>
          <div>
            <label className="text-xs text-gray-400 mb-1 block">Contenido</label>
            <textarea
              value={content}
              onChange={(e) => setContent(e.target.value)}
              placeholder="Contenido de la nota…"
              rows={8}
              className="w-full bg-[#0b0e14] border border-[#1f2630] rounded-lg px-3 py-2 text-sm text-white placeholder-gray-600 focus:outline-none focus:border-violet-500 resize-none font-mono"
            />
          </div>
          <div>
            <label className="text-xs text-gray-400 mb-1 block">Tags (separados por comas)</label>
            <input
              value={tagsRaw}
              onChange={(e) => setTagsRaw(e.target.value)}
              placeholder="rust, sistemas, arquitectura…"
              className="w-full bg-[#0b0e14] border border-[#1f2630] rounded-lg px-3 py-2 text-sm text-white placeholder-gray-600 focus:outline-none focus:border-violet-500"
            />
          </div>
        </div>
        <div className="flex justify-end gap-2 px-5 py-4 border-t border-[#1f2630]">
          <button
            onClick={onClose}
            className="px-4 py-2 text-sm text-gray-400 hover:text-white rounded-lg hover:bg-[#1f2630] transition-colors"
          >
            Cancelar
          </button>
          <button
            onClick={handleSave}
            disabled={!title.trim() || saving}
            className="px-4 py-2 text-sm bg-violet-600 hover:bg-violet-500 disabled:opacity-40 text-white rounded-lg transition-colors"
          >
            {saving ? "Guardando…" : "Guardar"}
          </button>
        </div>
      </div>
    </div>
  );
}

// ── Connect Modal ─────────────────────────────────────────────────────────────

function ConnectModal({
  fromNote,
  notes,
  onConnect,
  onClose,
}: {
  fromNote: Note;
  notes: Note[];
  onConnect: (toId: string, relation: string) => Promise<void>;
  onClose: () => void;
}) {
  const [toId, setToId] = useState("");
  const [relation, setRelation] = useState("related_to");
  const [saving, setSaving] = useState(false);
  const others = notes.filter((n) => n.id !== fromNote.id);

  async function handleConnect() {
    if (!toId || !relation.trim()) return;
    setSaving(true);
    await onConnect(toId, relation.trim());
    setSaving(false);
    onClose();
  }

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 backdrop-blur-sm">
      <div className="bg-[#11151c] border border-[#1f2630] rounded-xl shadow-2xl w-[420px]">
        <div className="flex items-center justify-between px-5 py-4 border-b border-[#1f2630]">
          <span className="text-sm font-semibold text-white">Conectar nota</span>
          <button onClick={onClose} className="text-gray-500 hover:text-white transition-colors">
            <X size={16} />
          </button>
        </div>
        <div className="p-5 space-y-4">
          <div>
            <label className="text-xs text-gray-400 mb-1 block">
              Desde: <span className="text-white">{fromNote.title}</span>
            </label>
          </div>
          <div>
            <label className="text-xs text-gray-400 mb-1 block">Hacia</label>
            <select
              value={toId}
              onChange={(e) => setToId(e.target.value)}
              className="w-full bg-[#0b0e14] border border-[#1f2630] rounded-lg px-3 py-2 text-sm text-white focus:outline-none focus:border-violet-500"
            >
              <option value="">Selecciona una nota…</option>
              {others.map((n) => (
                <option key={n.id} value={n.id}>{n.title}</option>
              ))}
            </select>
          </div>
          <div>
            <label className="text-xs text-gray-400 mb-1 block">Relación</label>
            <input
              value={relation}
              onChange={(e) => setRelation(e.target.value)}
              placeholder="related_to, depende_de, implementa…"
              className="w-full bg-[#0b0e14] border border-[#1f2630] rounded-lg px-3 py-2 text-sm text-white placeholder-gray-600 focus:outline-none focus:border-violet-500"
            />
          </div>
        </div>
        <div className="flex justify-end gap-2 px-5 py-4 border-t border-[#1f2630]">
          <button onClick={onClose} className="px-4 py-2 text-sm text-gray-400 hover:text-white rounded-lg hover:bg-[#1f2630] transition-colors">
            Cancelar
          </button>
          <button
            onClick={handleConnect}
            disabled={!toId || !relation.trim() || saving}
            className="px-4 py-2 text-sm bg-sky-600 hover:bg-sky-500 disabled:opacity-40 text-white rounded-lg transition-colors"
          >
            {saving ? "Conectando…" : "Conectar"}
          </button>
        </div>
      </div>
    </div>
  );
}

// ── Task Modal ────────────────────────────────────────────────────────────────

function TaskModal({
  onSave,
  onClose,
}: {
  onSave: (title: string, priority: number) => Promise<void>;
  onClose: () => void;
}) {
  const [title, setTitle] = useState("");
  const [priority, setPriority] = useState(2);
  const [saving, setSaving] = useState(false);

  async function handleSave() {
    if (!title.trim()) return;
    setSaving(true);
    await onSave(title.trim(), priority);
    setSaving(false);
    onClose();
  }

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 backdrop-blur-sm">
      <div className="bg-[#11151c] border border-[#1f2630] rounded-xl shadow-2xl w-[420px]">
        <div className="flex items-center justify-between px-5 py-4 border-b border-[#1f2630]">
          <span className="text-sm font-semibold text-white">Nueva tarea</span>
          <button onClick={onClose} className="text-gray-500 hover:text-white transition-colors">
            <X size={16} />
          </button>
        </div>
        <div className="p-5 space-y-4">
          <div>
            <label className="text-xs text-gray-400 mb-1 block">Título</label>
            <input
              autoFocus
              value={title}
              onChange={(e) => setTitle(e.target.value)}
              onKeyDown={(e) => e.key === "Enter" && handleSave()}
              placeholder="Descripción de la tarea…"
              className="w-full bg-[#0b0e14] border border-[#1f2630] rounded-lg px-3 py-2 text-sm text-white placeholder-gray-600 focus:outline-none focus:border-violet-500"
            />
          </div>
          <div>
            <label className="text-xs text-gray-400 mb-1 block">Prioridad</label>
            <div className="flex gap-2">
              {[1, 2, 3].map((p) => (
                <button
                  key={p}
                  onClick={() => setPriority(p)}
                  className={`flex-1 py-2 text-sm rounded-lg border transition-colors ${
                    priority === p
                      ? "bg-violet-600 border-violet-500 text-white"
                      : "border-[#1f2630] text-gray-400 hover:border-violet-500/50"
                  }`}
                >
                  {p === 1 ? "Alta" : p === 2 ? "Media" : "Baja"}
                </button>
              ))}
            </div>
          </div>
        </div>
        <div className="flex justify-end gap-2 px-5 py-4 border-t border-[#1f2630]">
          <button onClick={onClose} className="px-4 py-2 text-sm text-gray-400 hover:text-white rounded-lg hover:bg-[#1f2630] transition-colors">
            Cancelar
          </button>
          <button
            onClick={handleSave}
            disabled={!title.trim() || saving}
            className="px-4 py-2 text-sm bg-violet-600 hover:bg-violet-500 disabled:opacity-40 text-white rounded-lg transition-colors"
          >
            {saving ? "Creando…" : "Crear"}
          </button>
        </div>
      </div>
    </div>
  );
}

// ── Note Detail Panel ─────────────────────────────────────────────────────────

function NoteDetail({
  note,
  edges,
  notes,
  onEdit,
  onDelete,
  onConnect,
  onDeleteEdge,
  onClose,
}: {
  note: Note;
  edges: Edge[];
  notes: Note[];
  onEdit: () => void;
  onDelete: () => void;
  onConnect: () => void;
  onDeleteEdge: (id: string) => void;
  onClose: () => void;
}) {
  const myEdges = edges.filter(
    (e) => e.from_id === note.id || e.to_id === note.id
  );

  function noteName(id: string) {
    return notes.find((n) => n.id === id)?.title ?? id.slice(0, 8);
  }

  return (
    <div className="absolute right-0 top-0 bottom-0 w-80 bg-[#11151c] border-l border-[#1f2630] flex flex-col shadow-2xl z-10">
      {/* Header */}
      <div className="flex items-center justify-between px-4 py-3 border-b border-[#1f2630]">
        <span className="text-xs text-gray-400 font-medium uppercase tracking-wider">Nota</span>
        <div className="flex items-center gap-1">
          <button
            onClick={onEdit}
            title="Editar"
            className="p-1.5 text-gray-500 hover:text-violet-400 hover:bg-[#1f2630] rounded transition-colors"
          >
            <Edit3 size={14} />
          </button>
          <button
            onClick={onConnect}
            title="Conectar a otra nota"
            className="p-1.5 text-gray-500 hover:text-sky-400 hover:bg-[#1f2630] rounded transition-colors"
          >
            <Link2 size={14} />
          </button>
          <button
            onClick={onDelete}
            title="Eliminar"
            className="p-1.5 text-gray-500 hover:text-red-400 hover:bg-[#1f2630] rounded transition-colors"
          >
            <Trash2 size={14} />
          </button>
          <button
            onClick={onClose}
            className="p-1.5 text-gray-500 hover:text-white hover:bg-[#1f2630] rounded transition-colors"
          >
            <X size={14} />
          </button>
        </div>
      </div>

      {/* Content */}
      <div className="flex-1 overflow-y-auto p-4 space-y-4">
        <h2 className="text-base font-semibold text-white leading-tight">{note.title}</h2>

        {/* Tags */}
        {note.tags.length > 0 && (
          <div className="flex flex-wrap gap-1.5">
            {note.tags.map((t) => (
              <span
                key={t}
                className="inline-flex items-center gap-1 px-2 py-0.5 text-xs rounded-full"
                style={{ background: tagColor([t]) + "22", color: tagColor([t]) }}
              >
                <Tag size={10} />
                {t}
              </span>
            ))}
          </div>
        )}

        {/* Content */}
        {note.content && (
          <div>
            <div className="text-xs text-gray-500 mb-1.5 uppercase tracking-wider">Contenido</div>
            <p className="text-sm text-gray-300 whitespace-pre-wrap leading-relaxed">
              {note.content}
            </p>
          </div>
        )}

        {/* Edges */}
        {myEdges.length > 0 && (
          <div>
            <div className="text-xs text-gray-500 mb-2 uppercase tracking-wider">Conexiones</div>
            <div className="space-y-1.5">
              {myEdges.map((e) => {
                const isFrom = e.from_id === note.id;
                const otherId = isFrom ? e.to_id : e.from_id;
                return (
                  <div
                    key={e.id}
                    className="flex items-center justify-between gap-2 p-2 rounded-lg bg-[#0b0e14] border border-[#1f2630] group"
                  >
                    <div className="flex items-center gap-2 min-w-0">
                      <span className="text-gray-600 text-xs shrink-0">
                        {isFrom ? "→" : "←"}
                      </span>
                      <span className="text-xs text-gray-300 truncate">{noteName(otherId)}</span>
                      <span className="text-xs text-violet-400 shrink-0 italic">{e.relation}</span>
                    </div>
                    <button
                      onClick={() => onDeleteEdge(e.id)}
                      className="shrink-0 p-1 text-gray-600 hover:text-red-400 opacity-0 group-hover:opacity-100 transition-all rounded"
                    >
                      <X size={12} />
                    </button>
                  </div>
                );
              })}
            </div>
          </div>
        )}

        {/* Date */}
        <div className="text-xs text-gray-600">
          {new Date(note.created_at).toLocaleDateString("es", {
            day: "numeric",
            month: "short",
            year: "numeric",
          })}
        </div>
      </div>
    </div>
  );
}

// ── Tasks View ────────────────────────────────────────────────────────────────

const STATUS_LABELS: Record<string, string> = {
  pending: "Pendiente",
  "in-progress": "En progreso",
  done: "Completado",
};

const STATUS_COLORS: Record<string, string> = {
  pending: "#f59e0b",
  "in-progress": "#0ea5e9",
  done: "#10b981",
};

function TasksView() {
  const [tasks, setTasks] = useState<Task[]>([]);
  const [showModal, setShowModal] = useState(false);
  const [loading, setLoading] = useState(true);

  const load = useCallback(async () => {
    try {
      const t = await invoke<Task[]>("brain_list_tasks", { status: null });
      setTasks(t);
    } catch {
      /* ignore */
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => { load(); }, [load]);

  async function createTask(title: string, priority: number) {
    await invoke("brain_create_task", { title, priority });
    await load();
  }

  async function updateStatus(id: string, status: string) {
    await invoke("brain_update_task", { id, status, title: null, priority: null });
    await load();
  }

  async function deleteTask(id: string) {
    await invoke("brain_delete_task", { id });
    await load();
  }

  const columns = ["pending", "in-progress", "done"] as const;

  if (loading) {
    return (
      <div className="flex-1 flex items-center justify-center text-gray-600 text-sm">
        Cargando tareas…
      </div>
    );
  }

  return (
    <div className="flex-1 overflow-hidden flex flex-col">
      <div className="flex items-center justify-between px-4 py-3 border-b border-[#1f2630]">
        <span className="text-sm font-medium text-gray-300">
          {tasks.length} {tasks.length === 1 ? "tarea" : "tareas"}
        </span>
        <button
          onClick={() => setShowModal(true)}
          className="flex items-center gap-1.5 px-3 py-1.5 text-xs bg-violet-600 hover:bg-violet-500 text-white rounded-lg transition-colors"
        >
          <Plus size={12} />
          Nueva tarea
        </button>
      </div>

      <div className="flex-1 overflow-x-auto p-4">
        <div className="flex gap-4 h-full min-w-max">
          {columns.map((col) => {
            const colTasks = tasks.filter((t) => t.status === col);
            return (
              <div key={col} className="w-72 flex flex-col gap-3">
                <div className="flex items-center gap-2 pb-2 border-b border-[#1f2630]">
                  <span
                    className="w-2 h-2 rounded-full"
                    style={{ background: STATUS_COLORS[col] }}
                  />
                  <span className="text-xs font-medium text-gray-300">
                    {STATUS_LABELS[col]}
                  </span>
                  <span className="ml-auto text-xs text-gray-600">{colTasks.length}</span>
                </div>

                <div className="flex-1 overflow-y-auto space-y-2">
                  {colTasks.length === 0 && (
                    <div className="text-xs text-gray-700 text-center py-8">
                      Sin tareas
                    </div>
                  )}
                  {colTasks.map((t) => (
                    <div
                      key={t.id}
                      className="bg-[#11151c] border border-[#1f2630] rounded-lg p-3 group hover:border-[#2a3441] transition-colors"
                    >
                      <div className="flex items-start justify-between gap-2">
                        <span className="text-sm text-gray-200 leading-snug flex-1">
                          {t.title}
                        </span>
                        <button
                          onClick={() => deleteTask(t.id)}
                          className="shrink-0 p-1 text-gray-700 hover:text-red-400 opacity-0 group-hover:opacity-100 transition-all rounded"
                        >
                          <X size={12} />
                        </button>
                      </div>

                      <div className="flex items-center gap-2 mt-2">
                        <span
                          className="text-xs px-1.5 py-0.5 rounded"
                          style={{
                            background: STATUS_COLORS[col] + "22",
                            color: STATUS_COLORS[col],
                          }}
                        >
                          P{t.priority}
                        </span>
                        <div className="flex gap-1 ml-auto">
                          {columns
                            .filter((c) => c !== col)
                            .map((c) => (
                              <button
                                key={c}
                                onClick={() => updateStatus(t.id, c)}
                                className="text-xs px-2 py-0.5 rounded border border-[#1f2630] text-gray-500 hover:text-gray-200 hover:border-[#2a3441] transition-colors opacity-0 group-hover:opacity-100"
                              >
                                → {STATUS_LABELS[c].split(" ")[0]}
                              </button>
                            ))}
                        </div>
                      </div>
                    </div>
                  ))}
                </div>
              </div>
            );
          })}
        </div>
      </div>

      {showModal && (
        <TaskModal onSave={createTask} onClose={() => setShowModal(false)} />
      )}
    </div>
  );
}

// ── Graph View ────────────────────────────────────────────────────────────────

// Lazy-loaded to avoid SSR issues with canvas
let ForceGraph2D: React.ComponentType<Record<string, unknown>> | null = null;

function GraphView({
  notes,
  edges,
  search,
  onNodeClick,
  onNodeDblClick,
  selectedId,
}: {
  notes: Note[];
  edges: Edge[];
  search: string;
  onNodeClick: (note: Note) => void;
  onNodeDblClick: (note: Note) => void;
  selectedId: string | null;
}) {
  const containerRef = useRef<HTMLDivElement>(null);
  const [dims, setDims] = useState({ w: 800, h: 600 });
  const [fgLoaded, setFgLoaded] = useState(false);
  const [FG, setFG] = useState<React.ComponentType<Record<string, unknown>> | null>(null);
  const graphRef = useRef<{ zoomToFit: (ms?: number) => void; zoom: (k: number, ms?: number) => void } | null>(null);
  const q = search.toLowerCase();

  // Lazy load react-force-graph-2d
  useEffect(() => {
    if (ForceGraph2D) {
      setFG(() => ForceGraph2D);
      setFgLoaded(true);
      return;
    }
    import("react-force-graph-2d").then((mod) => {
      ForceGraph2D = (mod.default ?? mod) as React.ComponentType<Record<string, unknown>>;
      setFG(() => ForceGraph2D);
      setFgLoaded(true);
    });
  }, []);

  // Track container size
  useEffect(() => {
    const el = containerRef.current;
    if (!el) return;
    const ro = new ResizeObserver(() => {
      setDims({ w: el.clientWidth, h: el.clientHeight });
    });
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  // Build degree map
  const degree: Record<string, number> = {};
  for (const e of edges) {
    degree[e.from_id] = (degree[e.from_id] ?? 0) + 1;
    degree[e.to_id] = (degree[e.to_id] ?? 0) + 1;
  }

  const graphData: GraphData = {
    nodes: notes.map((n) => ({
      ...n,
      color: tagColor(n.tags),
      val: 1 + (degree[n.id] ?? 0),
    })),
    links: edges.map((e) => ({
      id: e.id,
      source: e.from_id,
      target: e.to_id,
      relation: e.relation,
    })),
  };

  const nodeCanvasObject = useCallback(
    (node: unknown, ctx: CanvasRenderingContext2D, globalScale: number) => {
      const n = node as GraphNode;
      const x = n.x ?? 0;
      const y = n.y ?? 0;
      const deg = degree[n.id] ?? 0;
      const r = Math.max(5, 4 + deg * 1.2);
      const isSelected = n.id === selectedId;
      const matchesSearch = q && n.title.toLowerCase().includes(q);
      const dimmed = q && !matchesSearch && !isSelected;

      // Glow for selected/matched
      if (isSelected || matchesSearch) {
        ctx.beginPath();
        ctx.arc(x, y, r + 4, 0, 2 * Math.PI);
        ctx.fillStyle = isSelected ? "rgba(56,189,248,0.25)" : "rgba(124,58,237,0.2)";
        ctx.fill();
      }

      // Node circle
      ctx.beginPath();
      ctx.arc(x, y, r, 0, 2 * Math.PI);
      ctx.fillStyle = dimmed
        ? "#1f2630"
        : isSelected
        ? "#38bdf8"
        : matchesSearch
        ? "#a78bfa"
        : n.color ?? "#7c3aed";
      ctx.fill();

      if (isSelected) {
        ctx.strokeStyle = "#fff";
        ctx.lineWidth = 1.5 / globalScale;
        ctx.stroke();
      }

      // Label
      if (globalScale > 0.8 && !dimmed) {
        const fontSize = Math.max(10, 11 / globalScale);
        ctx.font = `${fontSize}px Inter, system-ui, sans-serif`;
        ctx.textAlign = "center";
        ctx.textBaseline = "top";
        ctx.fillStyle = isSelected ? "#fff" : "#94a3b8";
        const label =
          n.title.length > 22 ? n.title.slice(0, 21) + "…" : n.title;
        ctx.fillText(label, x, y + r + 3 / globalScale);
      }
    },
    [selectedId, q, degree]
  );

  const linkCanvasObject = useCallback(
    (link: unknown, ctx: CanvasRenderingContext2D, globalScale: number) => {
      const l = link as GraphLink;
      const src = l.source as GraphNode;
      const tgt = l.target as GraphNode;
      const sx = src.x ?? 0, sy = src.y ?? 0;
      const tx = tgt.x ?? 0, ty = tgt.y ?? 0;
      if (!sx && !sy && !tx && !ty) return;

      const dx = tx - sx;
      const dy = ty - sy;
      const dist = Math.sqrt(dx * dx + dy * dy);
      if (dist === 0) return;

      ctx.beginPath();
      ctx.moveTo(sx, sy);
      ctx.lineTo(tx, ty);
      ctx.strokeStyle = "rgba(124,58,237,0.3)";
      ctx.lineWidth = 1 / globalScale;
      ctx.stroke();

      // Arrow
      const tgtR = Math.max(5, 4 + (degree[tgt.id] ?? 0) * 1.2);
      const ax = tx - (dx / dist) * (tgtR + 3);
      const ay = ty - (dy / dist) * (tgtR + 3);
      const angle = Math.atan2(dy, dx);
      const hs = 5 / globalScale;
      ctx.beginPath();
      ctx.moveTo(ax, ay);
      ctx.lineTo(ax - hs * Math.cos(angle - Math.PI / 6), ay - hs * Math.sin(angle - Math.PI / 6));
      ctx.lineTo(ax - hs * Math.cos(angle + Math.PI / 6), ay - hs * Math.sin(angle + Math.PI / 6));
      ctx.closePath();
      ctx.fillStyle = "rgba(124,58,237,0.5)";
      ctx.fill();

      // Relation label at midpoint
      if (globalScale > 1.5 && l.relation) {
        const mx = (sx + tx) / 2;
        const my = (sy + ty) / 2;
        ctx.font = `${9 / globalScale}px Inter, system-ui, sans-serif`;
        ctx.textAlign = "center";
        ctx.textBaseline = "middle";
        ctx.fillStyle = "rgba(124,58,237,0.7)";
        ctx.fillText(l.relation, mx, my);
      }
    },
    [degree]
  );

  const handleNodeClick = useCallback(
    (node: unknown) => {
      const n = node as GraphNode;
      onNodeClick(notes.find((x) => x.id === n.id) ?? n);
    },
    [notes, onNodeClick]
  );

  const handleNodeDblClick = useCallback(
    (node: unknown) => {
      const n = node as GraphNode;
      onNodeDblClick(notes.find((x) => x.id === n.id) ?? n);
    },
    [notes, onNodeDblClick]
  );

  if (!fgLoaded || !FG) {
    return (
      <div
        ref={containerRef}
        className="flex-1 flex items-center justify-center text-gray-600 text-sm"
      >
        Cargando grafo…
      </div>
    );
  }

  return (
    <div ref={containerRef} className="flex-1 relative overflow-hidden" style={{ background: BG_COLOR }}>
      <FG
        ref={graphRef}
        graphData={graphData as unknown as Record<string, unknown>}
        width={dims.w}
        height={dims.h}
        backgroundColor={BG_COLOR}
        nodeCanvasObject={nodeCanvasObject as unknown}
        nodeCanvasObjectMode={() => "replace"}
        linkCanvasObject={linkCanvasObject as unknown}
        linkCanvasObjectMode={() => "replace"}
        onNodeClick={handleNodeClick as unknown}
        onNodeRightClick={handleNodeDblClick as unknown}
        onBackgroundClick={() => onNodeClick({ id: "", title: "", content: "", tags: [], created_at: "" })}
        nodePointerAreaPaint={(node: unknown, color: string, ctx: CanvasRenderingContext2D) => {
          const n = node as GraphNode;
          const r = Math.max(5, 4 + (degree[n.id] ?? 0) * 1.2) + 4;
          ctx.fillStyle = color;
          ctx.beginPath();
          ctx.arc(n.x ?? 0, n.y ?? 0, r, 0, 2 * Math.PI);
          ctx.fill();
        }}
        cooldownTicks={80}
        d3AlphaDecay={0.02}
        d3VelocityDecay={0.3}
        linkDirectionalArrowLength={0}
        linkDirectionalParticles={0}
      />

      {/* Zoom controls */}
      <div className="absolute bottom-4 right-4 flex flex-col gap-1.5">
        <button
          onClick={() => graphRef.current?.zoom(1.5, 300)}
          className="w-8 h-8 flex items-center justify-center bg-[#11151c] border border-[#1f2630] rounded-lg text-gray-400 hover:text-white hover:border-violet-500/50 transition-colors"
        >
          <ZoomIn size={14} />
        </button>
        <button
          onClick={() => graphRef.current?.zoom(0.67, 300)}
          className="w-8 h-8 flex items-center justify-center bg-[#11151c] border border-[#1f2630] rounded-lg text-gray-400 hover:text-white hover:border-violet-500/50 transition-colors"
        >
          <ZoomOut size={14} />
        </button>
        <button
          onClick={() => graphRef.current?.zoomToFit(400)}
          className="w-8 h-8 flex items-center justify-center bg-[#11151c] border border-[#1f2630] rounded-lg text-gray-400 hover:text-white hover:border-violet-500/50 transition-colors"
        >
          <Maximize2 size={14} />
        </button>
      </div>
    </div>
  );
}

// ── BrainPane (root) ──────────────────────────────────────────────────────────

export default function BrainPane() {
  const [view, setView] = useState<"graph" | "tasks">("graph");
  const [notes, setNotes] = useState<Note[]>([]);
  const [edges, setEdges] = useState<Edge[]>([]);
  const [search, setSearch] = useState("");
  const [selectedNote, setSelectedNote] = useState<Note | null>(null);
  const [loading, setLoading] = useState(true);
  const [showNoteModal, setShowNoteModal] = useState(false);
  const [editingNote, setEditingNote] = useState<Note | null>(null);
  const [showConnectModal, setShowConnectModal] = useState(false);

  const loadGraph = useCallback(async () => {
    try {
      const data = await invoke<{ notes: Note[]; edges: Edge[] }>("brain_graph_data");
      setNotes(data.notes);
      setEdges(data.edges);
    } catch {
      /* ignore */
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => { loadGraph(); }, [loadGraph]);

  // ── Note CRUD

  async function createNote(title: string, content: string, tags: string[]) {
    await invoke("brain_create_note", { title, content, tags });
    await loadGraph();
  }

  async function updateNote(title: string, content: string, tags: string[]) {
    if (!editingNote) return;
    await invoke("brain_update_note", {
      id: editingNote.id,
      title,
      content,
      tags,
    });
    await loadGraph();
    // Refresh selected note
    setSelectedNote((prev) =>
      prev?.id === editingNote.id ? { ...prev, title, content, tags } : prev
    );
  }

  async function deleteNote(id: string) {
    if (!confirm("¿Eliminar esta nota?")) return;
    await invoke("brain_delete_note", { id });
    setSelectedNote(null);
    await loadGraph();
  }

  // ── Edge CRUD

  async function connectNotes(toId: string, relation: string) {
    if (!selectedNote) return;
    await invoke("brain_connect_notes", {
      fromId: selectedNote.id,
      toId,
      relation,
    });
    await loadGraph();
  }

  async function deleteEdge(id: string) {
    await invoke("brain_delete_edge", { id });
    await loadGraph();
  }

  // ── Node selection

  function handleNodeClick(note: Note) {
    if (!note.id) {
      setSelectedNote(null);
      return;
    }
    setSelectedNote((prev) => (prev?.id === note.id ? null : note));
  }

  function handleNodeDblClick(note: Note) {
    if (!note.id) return;
    setEditingNote(note);
    setShowNoteModal(true);
  }

  // ── Empty state

  if (loading) {
    return (
      <div className="flex-1 flex items-center justify-center text-gray-600 text-sm">
        Cargando brain…
      </div>
    );
  }

  return (
    <div className="flex flex-col h-full overflow-hidden">
      {/* Toolbar */}
      <div className="flex items-center gap-2 px-4 py-2.5 border-b border-[#1f2630] bg-[#11151c] shrink-0">
        {/* View toggle */}
        <div className="flex items-center gap-0.5 bg-[#0b0e14] border border-[#1f2630] rounded-lg p-0.5">
          <button
            onClick={() => setView("graph")}
            className={`flex items-center gap-1.5 px-3 py-1.5 text-xs rounded-md transition-colors ${
              view === "graph"
                ? "bg-violet-600 text-white"
                : "text-gray-500 hover:text-gray-300"
            }`}
          >
            <Network size={12} />
            Grafo
          </button>
          <button
            onClick={() => setView("tasks")}
            className={`flex items-center gap-1.5 px-3 py-1.5 text-xs rounded-md transition-colors ${
              view === "tasks"
                ? "bg-violet-600 text-white"
                : "text-gray-500 hover:text-gray-300"
            }`}
          >
            <CheckSquare size={12} />
            Tareas
          </button>
        </div>

        {/* Search (only in graph view) */}
        {view === "graph" && (
          <div className="flex-1 relative max-w-xs">
            <Search size={13} className="absolute left-2.5 top-1/2 -translate-y-1/2 text-gray-600" />
            <input
              value={search}
              onChange={(e) => setSearch(e.target.value)}
              placeholder="Buscar notas…"
              className="w-full bg-[#0b0e14] border border-[#1f2630] rounded-lg pl-7 pr-3 py-1.5 text-xs text-white placeholder-gray-600 focus:outline-none focus:border-violet-500/50"
            />
            {search && (
              <button
                onClick={() => setSearch("")}
                className="absolute right-2.5 top-1/2 -translate-y-1/2 text-gray-600 hover:text-gray-300"
              >
                <X size={11} />
              </button>
            )}
          </div>
        )}

        <div className="flex-1" />

        {/* Stats */}
        {view === "graph" && (
          <span className="text-xs text-gray-600">
            {notes.length} notas · {edges.length} enlaces
          </span>
        )}

        {/* New note button */}
        {view === "graph" && (
          <button
            onClick={() => {
              setEditingNote(null);
              setShowNoteModal(true);
            }}
            className="flex items-center gap-1.5 px-3 py-1.5 text-xs bg-violet-600 hover:bg-violet-500 text-white rounded-lg transition-colors"
          >
            <Plus size={12} />
            Nueva nota
          </button>
        )}
      </div>

      {/* Main content */}
      {view === "tasks" ? (
        <TasksView />
      ) : notes.length === 0 ? (
        /* Empty state */
        <div className="flex-1 flex flex-col items-center justify-center gap-4 text-center px-8" style={{ background: BG_COLOR }}>
          <div className="w-16 h-16 rounded-full bg-[#11151c] border border-[#1f2630] flex items-center justify-center">
            <Network size={28} className="text-violet-500" />
          </div>
          <div>
            <p className="text-white font-medium mb-1">Sin notas todavía</p>
            <p className="text-gray-500 text-sm">
              Crea tu primera nota para comenzar a construir tu grafo de conocimiento
            </p>
          </div>
          <button
            onClick={() => {
              setEditingNote(null);
              setShowNoteModal(true);
            }}
            className="flex items-center gap-2 px-4 py-2 bg-violet-600 hover:bg-violet-500 text-white text-sm rounded-lg transition-colors"
          >
            <Plus size={14} />
            Crear primera nota
          </button>
        </div>
      ) : (
        /* Graph */
        <div className="flex-1 relative overflow-hidden">
          <GraphView
            notes={notes}
            edges={edges}
            search={search}
            selectedId={selectedNote?.id ?? null}
            onNodeClick={handleNodeClick}
            onNodeDblClick={handleNodeDblClick}
          />

          {/* Detail panel */}
          {selectedNote && (
            <NoteDetail
              note={selectedNote}
              edges={edges}
              notes={notes}
              onEdit={() => {
                setEditingNote(selectedNote);
                setShowNoteModal(true);
              }}
              onDelete={() => deleteNote(selectedNote.id)}
              onConnect={() => setShowConnectModal(true)}
              onDeleteEdge={deleteEdge}
              onClose={() => setSelectedNote(null)}
            />
          )}
        </div>
      )}

      {/* Modals */}
      {showNoteModal && (
        <NoteModal
          initial={editingNote}
          onSave={editingNote ? updateNote : createNote}
          onClose={() => {
            setShowNoteModal(false);
            setEditingNote(null);
          }}
        />
      )}

      {showConnectModal && selectedNote && (
        <ConnectModal
          fromNote={selectedNote}
          notes={notes}
          onConnect={connectNotes}
          onClose={() => setShowConnectModal(false)}
        />
      )}
    </div>
  );
}
