import { useCallback, useEffect, useMemo, useRef, useState } from "react";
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
  Focus,
} from "lucide-react";

/** Cierra un modal con Escape — ninguno lo tenía; solo el click en la X o el fondo. */
function useEscapeClose(onClose: () => void) {
  useEffect(() => {
    function onKey(e: KeyboardEvent) {
      if (e.key === "Escape") onClose();
    }
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, [onClose]);
}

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

// Graph palette shared with the pIAr vault graph (its `lib/graph-theme.ts`
// DARK palette). The canvas inherits no CSS variables, so every value the
// renderer needs is spelled out here. Mnemos has no light mode, so only the
// dark half of that theme is carried over.
const TAG_COLORS = [
  "#4E9BF5", // blue
  "#4FD1A5", // green
  "#F2B23E", // amber
  "#E4574C", // red
  "#9298A3", // slate
];

const NODE_DEFAULT = "#9298A3";

// El lienzo va un escalón por encima del cromo de la app para que el grafo
// flote, pero en la rampa de Mnemos (neutro con tinte violeta), no en el
// azul-gris de pIAr: mantener aquel valor dejaba el panel con un tinte que no
// aparece en ninguna otra pantalla. El canvas no lee variables CSS, así que
// estos son los mismos valores que `--surface-3` y `--bg` en literal.
const GRAPH_BG = "#242437";
const BG_COLOR = "#0E0E15";

const PALETTE = {
  linkActive: "rgba(255,255,255,.92)",
  linkIdle: "rgba(196,208,232,.26)",
  nodeStroke: "rgba(255,255,255,.5)",
  nodeStrokeWidth: 1,
  activeStroke: "rgba(255,255,255,.95)",
  activeRing: "rgba(255,255,255,.35)",
  leaderLine: "rgba(255,255,255,.28)",
  labelBgActive: "rgba(24,30,40,.94)",
  labelBg: "rgba(24,30,40,.84)",
  labelTextActive: "#FFFFFF",
  labelTextNeighbor: "#DCE1E9",
  labelTextOther: "#AFB7C4",
  // Halo: a radial gradient painted under each dot, blended additively so
  // overlapping halos accumulate light instead of muddying each other. Only
  // works over a dark canvas — on a light one additive blending blows out.
  glowRadiusHub: 4.6,
  glowRadiusLeaf: 3.2,
  glowInnerRatio: 0.4,
  glowFade: "rgba(0,0,0,0)",
} as const;

// Halo opacity by weight: connected notes carry the graph's structure and glow
// hard; isolated ones sit back as texture. pIAr splits this by "key node vs
// background note"; Mnemos has no such split, so degree stands in for it.
const GLOW_ALPHA = { hub: 0.5, leaf: 0.26 } as const;

function tagColor(tags: string[]): string {
  if (!tags.length) return NODE_DEFAULT;
  let hash = 0;
  for (const c of tags[0]) hash = (hash * 31 + c.charCodeAt(0)) & 0xffff;
  return TAG_COLORS[hash % TAG_COLORS.length];
}

// The halo is built with `rgba(r,g,b,a)` stops, so the node colour has to be
// available as raw components. Memoised because this runs per node per frame.
const rgbCache = new Map<string, string>();
function rgbOf(hex: string): string {
  const hit = rgbCache.get(hex);
  if (hit) return hit;
  const v = parseInt(hex.slice(1), 16);
  const s = `${(v >> 16) & 255},${(v >> 8) & 255},${v & 255}`;
  rgbCache.set(hex, s);
  return s;
}

// Small dots that grow with degree, sqrt-scaled so a hub with 30 links reads as
// a hub without dwarfing everything else.
function nodeRadius(deg: number): number {
  return 3 + Math.sqrt(deg) * 1.7;
}

// d3's built-in `center` force only translates the centroid — it exerts no pull,
// so a note with no links drifts off on charge repulsion alone and never comes
// back, leaving one lonely dot in a corner. This is d3's forceX(0)+forceY(0) in
// one pass: a gentle tug toward the origin that gathers unlinked notes into a
// rim around the main cluster instead of scattering them.
interface SimNode {
  x: number;
  y: number;
  vx: number;
  vy: number;
}

function centerPull(strength: number) {
  let nodes: SimNode[] = [];
  const force = (alpha: number) => {
    const k = strength * alpha;
    for (const n of nodes) {
      n.vx -= n.x * k;
      n.vy -= n.y * k;
    }
  };
  force.initialize = (n: SimNode[]) => {
    nodes = n;
  };
  return force;
}

// Titles, arrowheads and relation names are noise at the zoomed-out overview —
// the graph should read as shape and colour first. They fade in once you zoom
// this much past the fitted view, which is where you're reading actual notes.
// Relative to the fit rather than absolute, because the zoom that fits 15 notes
// is nothing like the one that fits 500 — an absolute threshold would show
// every label on a small graph and none on a large one.
const DETAIL_FACTOR = 1.8;

const FIT_PADDING = 60;

// The zoom at which the settled layout fills the viewport — the same quantity
// zoomToFit lands on, computed from the node bounding box so it can be used as
// a stable baseline without reading state back out of the graph component.
function fitZoomFor(
  nodes: GraphNode[],
  dims: { w: number; h: number },
  padding: number
): number {
  let minX = Infinity, maxX = -Infinity, minY = Infinity, maxY = -Infinity;
  for (const n of nodes) {
    if (n.x == null || n.y == null) continue;
    if (n.x < minX) minX = n.x;
    if (n.x > maxX) maxX = n.x;
    if (n.y < minY) minY = n.y;
    if (n.y > maxY) maxY = n.y;
  }
  if (!Number.isFinite(minX)) return 1;
  const gw = Math.max(1, maxX - minX);
  const gh = Math.max(1, maxY - minY);
  const vw = Math.max(1, dims.w - padding * 2);
  const vh = Math.max(1, dims.h - padding * 2);
  return Math.min(vw / gw, vh / gh);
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
  useEscapeClose(onClose);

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
      <div
        role="dialog"
        aria-modal="true"
        aria-labelledby="note-modal-title"
        className="bg-surface border border-border rounded-xl shadow-2xl w-[560px] max-h-[80vh] flex flex-col"
      >
        <div className="flex items-center justify-between px-5 py-4 border-b border-border">
          <span id="note-modal-title" className="text-sm font-semibold text-text">
            {initial ? "Editar nota" : "Nueva nota"}
          </span>
          <button
            onClick={onClose}
            aria-label="Cerrar"
            className="text-text-dim hover:text-text transition-colors"
          >
            <X size={16} />
          </button>
        </div>
        <div className="flex-1 overflow-y-auto p-5 space-y-4">
          <div>
            <label className="text-xs text-text-muted mb-1 block">Título</label>
            <input
              autoFocus
              value={title}
              onChange={(e) => setTitle(e.target.value)}
              onKeyDown={(e) => e.key === "Enter" && handleSave()}
              placeholder="Título de la nota…"
              className="w-full bg-bg border border-border rounded-lg px-3 py-2 text-sm text-text placeholder-dim focus:outline-none focus:border-warm"
            />
          </div>
          <div>
            <label className="text-xs text-text-muted mb-1 block">Contenido</label>
            <textarea
              value={content}
              onChange={(e) => setContent(e.target.value)}
              placeholder="Contenido de la nota…"
              rows={8}
              className="w-full bg-bg border border-border rounded-lg px-3 py-2 text-sm text-text placeholder-dim focus:outline-none focus:border-warm resize-none font-mono"
            />
          </div>
          <div>
            <label className="text-xs text-text-muted mb-1 block">Tags (separados por comas)</label>
            <input
              value={tagsRaw}
              onChange={(e) => setTagsRaw(e.target.value)}
              placeholder="rust, sistemas, arquitectura…"
              className="w-full bg-bg border border-border rounded-lg px-3 py-2 text-sm text-text placeholder-dim focus:outline-none focus:border-warm"
            />
          </div>
        </div>
        <div className="flex justify-end gap-2 px-5 py-4 border-t border-border">
          <button
            onClick={onClose}
            className="px-4 py-2 text-sm text-text-muted hover:text-text rounded-lg hover:bg-surface-2 transition-colors"
          >
            Cancelar
          </button>
          <button
            onClick={handleSave}
            disabled={!title.trim() || saving}
            className="px-4 py-2 text-sm bg-primary hover:bg-primary/90 disabled:opacity-40 text-bg font-medium rounded-lg transition-colors"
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
  useEscapeClose(onClose);

  async function handleConnect() {
    if (!toId || !relation.trim()) return;
    setSaving(true);
    await onConnect(toId, relation.trim());
    setSaving(false);
    onClose();
  }

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 backdrop-blur-sm">
      <div
        role="dialog"
        aria-modal="true"
        aria-labelledby="connect-modal-title"
        className="bg-surface border border-border rounded-xl shadow-2xl w-[420px]"
      >
        <div className="flex items-center justify-between px-5 py-4 border-b border-border">
          <span id="connect-modal-title" className="text-sm font-semibold text-text">Conectar nota</span>
          <button
            onClick={onClose}
            aria-label="Cerrar"
            className="text-text-dim hover:text-text transition-colors"
          >
            <X size={16} />
          </button>
        </div>
        <div className="p-5 space-y-4">
          <div>
            <label className="text-xs text-text-muted mb-1 block">
              Desde: <span className="text-text">{fromNote.title}</span>
            </label>
          </div>
          <div>
            <label className="text-xs text-text-muted mb-1 block">Hacia</label>
            <select
              value={toId}
              onChange={(e) => setToId(e.target.value)}
              className="w-full bg-bg border border-border rounded-lg px-3 py-2 text-sm text-text focus:outline-none focus:border-warm"
            >
              <option value="">Selecciona una nota…</option>
              {others.map((n) => (
                <option key={n.id} value={n.id}>{n.title}</option>
              ))}
            </select>
          </div>
          <div>
            <label className="text-xs text-text-muted mb-1 block">Relación</label>
            <input
              value={relation}
              onChange={(e) => setRelation(e.target.value)}
              placeholder="related_to, depende_de, implementa…"
              className="w-full bg-bg border border-border rounded-lg px-3 py-2 text-sm text-text placeholder-dim focus:outline-none focus:border-warm"
            />
          </div>
        </div>
        <div className="flex justify-end gap-2 px-5 py-4 border-t border-border">
          <button onClick={onClose} className="px-4 py-2 text-sm text-text-muted hover:text-text rounded-lg hover:bg-surface-2 transition-colors">
            Cancelar
          </button>
          <button
            onClick={handleConnect}
            disabled={!toId || !relation.trim() || saving}
            className="px-4 py-2 text-sm bg-cold hover:bg-cold/90 disabled:opacity-40 text-bg font-medium rounded-lg transition-colors"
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
  useEscapeClose(onClose);

  async function handleSave() {
    if (!title.trim()) return;
    setSaving(true);
    await onSave(title.trim(), priority);
    setSaving(false);
    onClose();
  }

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 backdrop-blur-sm">
      <div
        role="dialog"
        aria-modal="true"
        aria-labelledby="task-modal-title"
        className="bg-surface border border-border rounded-xl shadow-2xl w-[420px]"
      >
        <div className="flex items-center justify-between px-5 py-4 border-b border-border">
          <span id="task-modal-title" className="text-sm font-semibold text-text">Nueva tarea</span>
          <button
            onClick={onClose}
            aria-label="Cerrar"
            className="text-text-dim hover:text-text transition-colors"
          >
            <X size={16} />
          </button>
        </div>
        <div className="p-5 space-y-4">
          <div>
            <label className="text-xs text-text-muted mb-1 block">Título</label>
            <input
              autoFocus
              value={title}
              onChange={(e) => setTitle(e.target.value)}
              onKeyDown={(e) => e.key === "Enter" && handleSave()}
              placeholder="Descripción de la tarea…"
              className="w-full bg-bg border border-border rounded-lg px-3 py-2 text-sm text-text placeholder-dim focus:outline-none focus:border-warm"
            />
          </div>
          <div>
            <label className="text-xs text-text-muted mb-1 block">Prioridad</label>
            <div className="flex gap-2">
              {[1, 2, 3].map((p) => (
                <button
                  key={p}
                  onClick={() => setPriority(p)}
                  aria-pressed={priority === p}
                  className={`flex-1 py-2 text-sm rounded-lg border transition-colors ${
                    priority === p
                      ? "bg-primary border-primary text-bg font-medium"
                      : "border-border text-text-muted hover:border-warm/50"
                  }`}
                >
                  {p === 1 ? "Alta" : p === 2 ? "Media" : "Baja"}
                </button>
              ))}
            </div>
          </div>
        </div>
        <div className="flex justify-end gap-2 px-5 py-4 border-t border-border">
          <button onClick={onClose} className="px-4 py-2 text-sm text-text-muted hover:text-text rounded-lg hover:bg-surface-2 transition-colors">
            Cancelar
          </button>
          <button
            onClick={handleSave}
            disabled={!title.trim() || saving}
            className="px-4 py-2 text-sm bg-primary hover:bg-primary/90 disabled:opacity-40 text-bg font-medium rounded-lg transition-colors"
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
  isolated,
  onToggleIsolate,
  onEdit,
  onDelete,
  onConnect,
  onDeleteEdge,
  onClose,
}: {
  note: Note;
  edges: Edge[];
  notes: Note[];
  /** Si el grafo de fondo muestra solo esta nota + sus vecinos directos. */
  isolated: boolean;
  onToggleIsolate: () => void;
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
    <div className="absolute right-0 top-0 bottom-0 w-80 bg-surface border-l border-border flex flex-col shadow-2xl z-10">
      {/* Header */}
      <div className="flex items-center justify-between px-4 py-3 border-b border-border">
        <span className="text-xs text-text-muted font-medium uppercase tracking-wider">Nota</span>
        <div className="flex items-center gap-1">
          <button
            onClick={onToggleIsolate}
            title={isolated ? "Mostrar todo el grafo" : "Aislar esta nota y sus vecinos"}
            aria-label={isolated ? "Mostrar todo el grafo" : "Aislar esta nota y sus vecinos"}
            aria-pressed={isolated}
            className={`p-1.5 rounded transition-colors ${
              isolated
                ? "text-warm bg-surface-2"
                : "text-text-dim hover:text-warm hover:bg-surface-2"
            }`}
          >
            <Focus size={14} />
          </button>
          <button
            onClick={onEdit}
            title="Editar"
            aria-label="Editar"
            className="p-1.5 text-text-dim hover:text-warm hover:bg-surface-2 rounded transition-colors"
          >
            <Edit3 size={14} />
          </button>
          <button
            onClick={onConnect}
            title="Conectar a otra nota"
            aria-label="Conectar a otra nota"
            className="p-1.5 text-text-dim hover:text-cold hover:bg-surface-2 rounded transition-colors"
          >
            <Link2 size={14} />
          </button>
          <button
            onClick={onDelete}
            title="Eliminar"
            aria-label="Eliminar nota"
            className="p-1.5 text-text-dim hover:text-danger hover:bg-surface-2 rounded transition-colors"
          >
            <Trash2 size={14} />
          </button>
          <button
            onClick={onClose}
            aria-label="Cerrar"
            className="p-1.5 text-text-dim hover:text-text hover:bg-surface-2 rounded transition-colors"
          >
            <X size={14} />
          </button>
        </div>
      </div>

      {/* Content */}
      <div className="flex-1 overflow-y-auto p-4 space-y-4">
        <h2 className="text-base font-semibold text-text leading-tight">{note.title}</h2>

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
            <div className="text-xs text-text-dim mb-1.5 uppercase tracking-wider">Contenido</div>
            <p className="text-sm text-text-muted whitespace-pre-wrap leading-relaxed">
              {note.content}
            </p>
          </div>
        )}

        {/* Edges */}
        {myEdges.length > 0 && (
          <div>
            <div className="text-xs text-text-dim mb-2 uppercase tracking-wider">Conexiones</div>
            <div className="space-y-1.5">
              {myEdges.map((e) => {
                const isFrom = e.from_id === note.id;
                const otherId = isFrom ? e.to_id : e.from_id;
                return (
                  <div
                    key={e.id}
                    className="flex items-center justify-between gap-2 p-2 rounded-lg bg-bg border border-border group"
                  >
                    <div className="flex items-center gap-2 min-w-0">
                      <span className="text-text-dim text-xs shrink-0">
                        {isFrom ? "→" : "←"}
                      </span>
                      <span className="text-xs text-text-muted truncate">{noteName(otherId)}</span>
                      <span className="text-xs text-warm shrink-0 italic">{e.relation}</span>
                    </div>
                    <button
                      onClick={() => onDeleteEdge(e.id)}
                      aria-label={`Quitar conexión con ${noteName(otherId)}`}
                      className="shrink-0 p-1 text-text-dim hover:text-danger opacity-0 group-hover:opacity-100 focus-visible:opacity-100 transition-all rounded"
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
        <div className="text-xs text-text-dim">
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
      <div className="flex-1 flex items-center justify-center text-text-dim text-sm">
        Cargando tareas…
      </div>
    );
  }

  return (
    <div className="flex-1 overflow-hidden flex flex-col">
      <div className="flex items-center justify-between px-4 py-3 border-b border-border">
        <span className="text-sm font-medium text-text-muted">
          {tasks.length} {tasks.length === 1 ? "tarea" : "tareas"}
        </span>
        <button
          onClick={() => setShowModal(true)}
          className="flex items-center gap-1.5 px-3 py-1.5 text-xs bg-primary hover:bg-primary/90 text-bg font-medium rounded-lg transition-colors"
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
                <div className="flex items-center gap-2 pb-2 border-b border-border">
                  <span
                    className="w-2 h-2 rounded-full"
                    style={{ background: STATUS_COLORS[col] }}
                  />
                  <span className="text-xs font-medium text-text-muted">
                    {STATUS_LABELS[col]}
                  </span>
                  <span className="ml-auto text-xs text-text-dim">{colTasks.length}</span>
                </div>

                <div className="flex-1 overflow-y-auto space-y-2">
                  {colTasks.length === 0 && (
                    <div className="text-xs text-text-dim text-center py-8">
                      Sin tareas
                    </div>
                  )}
                  {colTasks.map((t) => (
                    <div
                      key={t.id}
                      className="bg-surface border border-border rounded-lg p-3 group hover:border-border-strong transition-colors"
                    >
                      <div className="flex items-start justify-between gap-2">
                        <span className="text-sm text-text leading-snug flex-1">
                          {t.title}
                        </span>
                        <button
                          onClick={() => deleteTask(t.id)}
                          aria-label={`Eliminar tarea: ${t.title}`}
                          className="shrink-0 p-1 text-text-dim hover:text-danger opacity-0 group-hover:opacity-100 focus-visible:opacity-100 transition-all rounded"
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
                                aria-label={`Mover "${t.title}" a ${STATUS_LABELS[c]}`}
                                className="text-xs px-2 py-0.5 rounded border border-border text-text-dim hover:text-text hover:border-border-strong transition-colors opacity-0 group-hover:opacity-100 focus-visible:opacity-100"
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
  // Start at 0x0 (unmeasured) rather than a hardcoded guess: in Tauri's
  // WebKitGTK webview the container can report the wrong size — or 0 — on
  // first paint because GTK hasn't finished allocating the widget yet.
  // Seeding the force simulation with a bogus size clumps every node around
  // the wrong center, and since cooldownTicks is low it never recovers once
  // the real size arrives. We gate mounting the graph on a real measurement.
  const [dims, setDims] = useState({ w: 0, h: 0 });
  const [fgLoaded, setFgLoaded] = useState(false);
  const [FG, setFG] = useState<React.ComponentType<Record<string, unknown>> | null>(null);
  const graphRef = useRef<{
    zoomToFit: (ms?: number, padding?: number) => void;
    zoom: (k: number, ms?: number) => void;
    d3ReheatSimulation: () => void;
    d3Force: {
      (name: string): { strength?: (v: number) => unknown; distance?: (v: number) => unknown; distanceMax?: (v: number) => unknown } | undefined;
      (name: string, force: unknown): unknown;
    };
  } | null>(null);
  const hasFitOnce = useRef(false);
  // Zoom at which the graph fits the viewport — the baseline the detail
  // threshold is measured against. Set once the fit animation settles.
  const fitZoom = useRef(1);
  // nodePointerAreaPaint isn't handed the current scale, but the hit area has to
  // match the constant-screen-size dots, so stash the scale each render pass.
  const scaleRef = useRef(1);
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

  // Track container size. ResizeObserver's first callback can still fire
  // with a stale/zero size in WebKitGTK, so we keep listening rather than
  // measuring once — the graph only mounts once w/h are both real (below).
  useEffect(() => {
    const el = containerRef.current;
    if (!el) return;
    const measure = () => setDims({ w: el.clientWidth, h: el.clientHeight });
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  const dimsReady = dims.w > 0 && dims.h > 0;

  // Once the webview reports its real size after an unready/incorrect
  // initial measurement, reheat so nodes seeded at the wrong center
  // (or the origin) redistribute instead of staying clumped.
  useEffect(() => {
    if (dimsReady && hasFitOnce.current) {
      graphRef.current?.d3ReheatSimulation();
    }
  }, [dims.w, dims.h, dimsReady]);

  // Tune the simulation for the even, roughly circular spread of the reference.
  // Repulsion scales with node count: a big graph needs it to avoid collapsing
  // into a hairball, but applying that same strength to a handful of notes
  // flings the unlinked ones into the corners and leaves the middle empty.
  const nodeCount = notes.length;
  useEffect(() => {
    if (!dimsReady || !FG) return;
    const fg = graphRef.current;
    if (!fg?.d3Force) return;
    fg.d3Force("charge")?.strength?.(-(24 + Math.min(90, nodeCount * 1.6)));
    fg.d3Force("charge")?.distanceMax?.(500);
    fg.d3Force("link")?.distance?.(38);
    fg.d3Force("centerPull", centerPull(0.09));
    fg.d3ReheatSimulation();
  }, [dimsReady, FG, nodeCount]);

  // Build degree map
  const degree: Record<string, number> = {};
  for (const e of edges) {
    degree[e.from_id] = (degree[e.from_id] ?? 0) + 1;
    degree[e.to_id] = (degree[e.to_id] ?? 0) + 1;
  }

  // Neighbourhood of the selected note. Selecting a note pushes everything it
  // isn't connected to into the background, so one note's corner of the graph
  // can be read without filtering the rest away.
  const neighbors = new Set<string>();
  if (selectedId) {
    neighbors.add(selectedId);
    for (const e of edges) {
      if (e.from_id === selectedId) neighbors.add(e.to_id);
      if (e.to_id === selectedId) neighbors.add(e.from_id);
    }
  }

  // Two notes are often joined by more than one relation (`precedes` and
  // `followed_by` both connect consecutive dailies). Every such edge shares the
  // same two endpoints, so their labels would stack on one point and render as
  // mush. Give each edge its slot within the group joining that pair, so the
  // labels can be spread out along the line.
  const linkSlot: Record<string, { i: number; n: number }> = {};
  {
    const groups: Record<string, string[]> = {};
    for (const e of edges) {
      const key =
        e.from_id < e.to_id ? `${e.from_id}|${e.to_id}` : `${e.to_id}|${e.from_id}`;
      (groups[key] ??= []).push(e.id);
    }
    for (const ids of Object.values(groups)) {
      ids.forEach((id, i) => {
        linkSlot[id] = { i, n: ids.length };
      });
    }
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
      scaleRef.current = globalScale;
      const deg = degree[n.id] ?? 0;
      // Divided by the scale so a dot keeps the same size on screen at any zoom.
      // In graph units it would balloon whenever a sparse graph fits at high
      // zoom, and the reference look depends on the dots staying small.
      const r = nodeRadius(deg) / globalScale;
      const isSelected = n.id === selectedId;
      const matchesSearch = q && n.title.toLowerCase().includes(q);
      const color = n.color ?? NODE_DEFAULT;

      // Two independent ways of pushing a node back: a search that it misses,
      // or a selected note whose neighbourhood it is outside of.
      const outOfFocus = selectedId ? !neighbors.has(n.id) : false;
      const dimmed = q ? !matchesSearch && !isSelected : false;
      ctx.globalAlpha = dimmed ? 0.16 : outOfFocus ? 0.5 : 1;

      // Additive halo. Hubs burn brighter than leaves so the graph's structure
      // is legible as light before any label is read.
      const isHub = deg > 0;
      const glowR =
        r * (isHub ? PALETTE.glowRadiusHub : PALETTE.glowRadiusLeaf);
      const gradient = ctx.createRadialGradient(
        x, y, r * PALETTE.glowInnerRatio,
        x, y, glowR
      );
      gradient.addColorStop(
        0,
        `rgba(${rgbOf(color)},${isHub ? GLOW_ALPHA.hub : GLOW_ALPHA.leaf})`
      );
      gradient.addColorStop(1, PALETTE.glowFade);
      ctx.globalCompositeOperation = "lighter";
      ctx.beginPath();
      ctx.arc(x, y, glowR, 0, 2 * Math.PI);
      ctx.fillStyle = gradient;
      ctx.fill();
      ctx.globalCompositeOperation = "source-over";

      // Dot with a hairline rim: the rim keeps dots apart where a cluster packs
      // them tight enough that the fills would merge into one blob.
      ctx.beginPath();
      ctx.arc(x, y, r, 0, 2 * Math.PI);
      ctx.fillStyle = isSelected ? "#ffffff" : color;
      ctx.fill();
      ctx.lineWidth = PALETTE.nodeStrokeWidth / globalScale;
      ctx.strokeStyle = PALETTE.nodeStroke;
      ctx.stroke();

      // Selected note: bright rim plus a detached ring, so it stays findable
      // even where the graph is dense.
      if (isSelected) {
        ctx.lineWidth = 2 / globalScale;
        ctx.strokeStyle = PALETTE.activeStroke;
        ctx.stroke();
        ctx.beginPath();
        ctx.arc(x, y, r + 6 / globalScale, 0, 2 * Math.PI);
        ctx.lineWidth = 1 / globalScale;
        ctx.strokeStyle = PALETTE.activeRing;
        ctx.stroke();
      }

      ctx.globalAlpha = 1;
    },
    [selectedId, q, degree, neighbors]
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

      // Edges touching the selected note light up white and thicken; the rest
      // stay as faint structure. With nothing selected the whole graph reads
      // at the idle weight.
      const touchesActive =
        !!selectedId && (src.id === selectedId || tgt.id === selectedId);
      ctx.beginPath();
      ctx.moveTo(sx, sy);
      ctx.lineTo(tx, ty);
      ctx.strokeStyle = touchesActive ? PALETTE.linkActive : PALETTE.linkIdle;
      ctx.lineWidth = (touchesActive ? 1.4 : 0.6) / globalScale;
      ctx.stroke();

      // Direction and relation are detail: hidden in the overview, shown when
      // you zoom in far enough to be reading individual notes.
      if (globalScale <= fitZoom.current * DETAIL_FACTOR) return;

      const tgtR = nodeRadius(degree[tgt.id] ?? 0) / globalScale;
      const ax = tx - (dx / dist) * (tgtR + 3 / globalScale);
      const ay = ty - (dy / dist) * (tgtR + 3 / globalScale);
      const angle = Math.atan2(dy, dx);
      const hs = 5 / globalScale;
      ctx.beginPath();
      ctx.moveTo(ax, ay);
      ctx.lineTo(ax - hs * Math.cos(angle - Math.PI / 6), ay - hs * Math.sin(angle - Math.PI / 6));
      ctx.lineTo(ax - hs * Math.cos(angle + Math.PI / 6), ay - hs * Math.sin(angle + Math.PI / 6));
      ctx.closePath();
      ctx.fillStyle = touchesActive ? PALETTE.linkActive : PALETTE.linkIdle;
      ctx.fill();

      if (l.relation) {
        // Spread the labels of parallel edges along the line and to alternating
        // sides of it. Sliding along the line does the real work — a purely
        // perpendicular nudge can't pull wide text apart on a shallow diagonal.
        //
        // `flip` measures the offset along the pair's canonical direction
        // rather than each link's own. The edges joining two notes are
        // reciprocal (A precedes B, B followed_by A), so "37% from my source"
        // resolves to the very same point for both, which is exactly the
        // collision this is meant to avoid.
        const { i, n } = linkSlot[l.id] ?? { i: 0, n: 1 };
        const flip = src.id < tgt.id ? 1 : -1;
        const t = n === 1 ? 0.5 : 0.5 + (i - (n - 1) / 2) * 0.26 * flip;
        const off = n === 1 ? 0 : (7 / globalScale) * (i % 2 === 0 ? 1 : -1) * flip;
        const mx = sx + dx * t - (dy / dist) * off;
        const my = sy + dy * t + (dx / dist) * off;
        ctx.font = `${9 / globalScale}px Inter, system-ui, sans-serif`;
        ctx.textAlign = "center";
        ctx.textBaseline = "middle";
        ctx.fillStyle = touchesActive
          ? PALETTE.labelTextNeighbor
          : PALETTE.labelTextOther;
        ctx.fillText(l.relation, mx, my);
      }
    },
    [degree, linkSlot, selectedId]
  );

  // Outer bound on the layout, as in pIAr. `centerPull` above is a gentle,
  // always-on tug that keeps the cluster compact; this is the hard edge that
  // stops a strongly repelled note from flying off where no zoom-to-fit can
  // frame it sensibly. The radius grows with the graph so a large vault is not
  // crushed into the same disc as a small one.
  const containRadius = 160 + Math.sqrt(Math.max(1, nodeCount)) * 18;
  const containNodes = useCallback(() => {
    for (const n of graphData.nodes) {
      if (n.x == null || n.y == null) continue;
      const d = Math.hypot(n.x, n.y);
      if (d > containRadius) {
        // Ease back rather than snap to the boundary: a hard clamp makes nodes
        // stick to the rim and visibly judder against it.
        const s = 1 - (1 - containRadius / d) * 0.25;
        n.x *= s;
        n.y *= s;
      }
    }
  }, [graphData.nodes, containRadius]);

  // Labels are painted after the graph, not inside nodeCanvasObject, for two
  // reasons: they must sit above every dot and edge rather than under whichever
  // node happens to draw later, and laying them out needs to see all of them at
  // once to keep them from stacking.
  const renderLabels = useCallback(
    (ctx: CanvasRenderingContext2D, globalScale: number) => {
      const k = globalScale;
      const detail = k > fitZoom.current * DETAIL_FACTOR;

      const visible = graphData.nodes.filter((n) => {
        if (n.x == null || n.y == null) return false;
        if (n.id === selectedId) return true;
        if (q) return n.title.toLowerCase().includes(q);
        return detail;
      });
      if (!visible.length) return;

      const fontSize = Math.max(9.5, 11 / k);
      const lineHeight = fontSize * 1.55;
      const pad = 4 / k;

      const label = (n: GraphNode) =>
        n.title.length > 26 ? n.title.slice(0, 25) + "…" : n.title;

      // Nudge each label up or down in alternating steps until it clears the
      // ones already placed. Without this, notes that the simulation stacked
      // vertically produce a column of overlapping text.
      const placed: { x: number; y: number; w: number; h: number }[] = [];
      const layout = (n: GraphNode) => {
        ctx.font = `${fontSize}px Inter, system-ui, sans-serif`;
        const w = ctx.measureText(label(n)).width + pad * 2;
        const r = nodeRadius(degree[n.id] ?? 0) / k;
        const x = (n.x as number) + r + 6 / k;
        let y = n.y as number;
        let dir = 1;
        for (let t = 0; t < 8; t++) {
          const hit = placed.some(
            (p) =>
              Math.abs(p.y - y) < lineHeight && x < p.x + p.w && p.x < x + w
          );
          if (!hit) break;
          y = (n.y as number) + dir * lineHeight * 0.9 * Math.ceil((t + 1) / 2);
          dir = -dir;
        }
        placed.push({ x, y, w, h: lineHeight });
        return { x, y, w, r };
      };

      const draw = (n: GraphNode) => {
        const isSelected = n.id === selectedId;
        const inFocus = !selectedId || neighbors.has(n.id);
        const { x, y, w, r } = layout(n);

        // Leader line back to the dot, drawn only when the label had to move —
        // otherwise it would be a stub hidden under the chip.
        if (Math.abs(y - (n.y as number)) > 1) {
          ctx.strokeStyle = PALETTE.leaderLine;
          ctx.lineWidth = 0.6 / k;
          ctx.beginPath();
          ctx.moveTo((n.x as number) + r, n.y as number);
          ctx.lineTo(x - pad, y);
          ctx.stroke();
        }

        // Chip behind the text: over a busy graph, bare text on canvas is
        // unreadable wherever it crosses an edge.
        ctx.fillStyle = isSelected ? PALETTE.labelBgActive : PALETTE.labelBg;
        ctx.beginPath();
        if (ctx.roundRect) {
          ctx.roundRect(x - pad, y - lineHeight / 2, w, lineHeight, 4 / k);
        } else {
          ctx.rect(x - pad, y - lineHeight / 2, w, lineHeight);
        }
        ctx.fill();

        ctx.fillStyle = isSelected
          ? PALETTE.labelTextActive
          : inFocus
          ? PALETTE.labelTextNeighbor
          : PALETTE.labelTextOther;
        ctx.font = `${isSelected ? "600 " : ""}${fontSize}px Inter, system-ui, sans-serif`;
        ctx.textAlign = "left";
        ctx.textBaseline = "middle";
        ctx.fillText(label(n), x, y);
      };

      // The selected note lays out first so it wins the slot next to its dot.
      visible.filter((n) => n.id === selectedId).forEach(draw);
      visible.filter((n) => n.id !== selectedId).forEach(draw);
    },
    [graphData.nodes, selectedId, q, degree, neighbors]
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

  // The container is always the same element, positioned to fill its parent
  // (which is `relative`). `flex-1` was wrong here: the parent is a block box,
  // so flex-1 collapsed the height to the text line and the measurement gate
  // below never opened — the pane stayed on "Cargando grafo…" forever.
  return (
    <div
      ref={containerRef}
      className="absolute inset-0 overflow-hidden"
      style={{ background: GRAPH_BG }}
      role="group"
      aria-label={`Grafo de conocimiento: ${graphData.nodes.length} notas y ${graphData.links.length} conexiones. Se explora con el ratón; los controles de zoom y el panel de notas son accesibles por teclado.`}
    >
      {!fgLoaded || !FG || !dimsReady ? (
        <div className="w-full h-full flex items-center justify-center text-text-muted text-sm">
          Cargando grafo…
        </div>
      ) : (
        <>
      <FG
        ref={graphRef}
        graphData={graphData as unknown as Record<string, unknown>}
        width={dims.w}
        height={dims.h}
        backgroundColor={GRAPH_BG}
        nodeCanvasObject={nodeCanvasObject as unknown}
        nodeCanvasObjectMode={() => "replace"}
        linkCanvasObject={linkCanvasObject as unknown}
        linkCanvasObjectMode={() => "replace"}
        onNodeClick={handleNodeClick as unknown}
        onNodeRightClick={handleNodeDblClick as unknown}
        onBackgroundClick={() => onNodeClick({ id: "", title: "", content: "", tags: [], created_at: "" })}
        nodePointerAreaPaint={(node: unknown, color: string, ctx: CanvasRenderingContext2D) => {
          const n = node as GraphNode;
          // Padded well past the visual radius: the dots are small now, so the
          // click target has to be generous to stay usable. Same screen-space
          // scaling as the drawn dot, or the hit area drifts out of alignment.
          const r = (nodeRadius(degree[n.id] ?? 0) + 6) / scaleRef.current;
          ctx.fillStyle = color;
          ctx.beginPath();
          ctx.arc(n.x ?? 0, n.y ?? 0, r, 0, 2 * Math.PI);
          ctx.fill();
        }}
        onRenderFramePost={renderLabels as unknown}
        onEngineTick={containNodes as unknown}
        // pIAr's damping: a higher velocity decay settles the layout without
        // the jitter the previous 0.3 left on every reheat.
        cooldownTicks={140}
        d3AlphaDecay={0.035}
        d3VelocityDecay={0.62}
        linkDirectionalArrowLength={0}
        linkDirectionalParticles={0}
        onEngineStop={() => {
          hasFitOnce.current = true;
          // Derive the fitted zoom from the settled layout with the same maths
          // zoomToFit uses, rather than reading it back off the component —
          // the getter doesn't reliably return a number here, which left the
          // baseline at 1 and showed every label on the overview.
          fitZoom.current = fitZoomFor(graphData.nodes, dims, FIT_PADDING);
          graphRef.current?.zoomToFit(400, FIT_PADDING);
        }}
      />

      {/* Zoom controls */}
      <div className="absolute bottom-4 right-4 flex flex-col gap-1.5">
        <button
          onClick={() => graphRef.current?.zoom(scaleRef.current * 1.5, 300)}
          aria-label="Acercar"
          className="w-8 h-8 flex items-center justify-center bg-surface border border-border rounded-lg text-text-muted hover:text-text hover:border-warm/50 transition-colors"
        >
          <ZoomIn size={14} />
        </button>
        <button
          onClick={() => graphRef.current?.zoom(scaleRef.current / 1.5, 300)}
          aria-label="Alejar"
          className="w-8 h-8 flex items-center justify-center bg-surface border border-border rounded-lg text-text-muted hover:text-text hover:border-warm/50 transition-colors"
        >
          <ZoomOut size={14} />
        </button>
        <button
          onClick={() => graphRef.current?.zoomToFit(400)}
          aria-label="Ajustar todo el grafo a la vista"
          className="w-8 h-8 flex items-center justify-center bg-surface border border-border rounded-lg text-text-muted hover:text-text hover:border-warm/50 transition-colors"
        >
          <Maximize2 size={14} />
        </button>
      </div>
        </>
      )}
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
  // Aislar: en vez de atenuar el resto del grafo (lo que ya hacía GraphView al
  // seleccionar un nodo), lo QUITA — deja solo la nota y sus vecinos directos.
  // Con un grafo grande, atenuar sigue dibujando cientos de nodos de fondo; esto
  // es lo que de verdad hace falta para mirar un rincón del grafo sin ruido.
  const [isolate, setIsolate] = useState(false);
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

  // Vecinos directos de la nota seleccionada — mismo cálculo que ya hacía
  // GraphView para atenuar, reutilizado aquí para filtrar de verdad.
  const { visibleNotes, visibleEdges } = useMemo(() => {
    if (!isolate || !selectedNote) return { visibleNotes: notes, visibleEdges: edges };
    const keep = new Set([selectedNote.id]);
    for (const e of edges) {
      if (e.from_id === selectedNote.id) keep.add(e.to_id);
      if (e.to_id === selectedNote.id) keep.add(e.from_id);
    }
    return {
      visibleNotes: notes.filter((n) => keep.has(n.id)),
      visibleEdges: edges.filter((e) => keep.has(e.from_id) && keep.has(e.to_id)),
    };
  }, [isolate, selectedNote, notes, edges]);

  // ── Empty state

  if (loading) {
    return (
      <div className="flex-1 flex items-center justify-center text-text-dim text-sm">
        Cargando brain…
      </div>
    );
  }

  return (
    <div className="flex flex-col h-full overflow-hidden">
      {/* Toolbar */}
      <div className="flex items-center gap-2 px-4 py-2.5 border-b border-border bg-surface shrink-0">
        {/* View toggle */}
        <div className="flex items-center gap-0.5 bg-bg border border-border rounded-lg p-0.5">
          <button
            onClick={() => setView("graph")}
            aria-pressed={view === "graph"}
            className={`flex items-center gap-1.5 px-3 py-1.5 text-xs rounded-md transition-colors ${
              view === "graph"
                ? "bg-primary text-bg font-medium"
                : "text-text-dim hover:text-text"
            }`}
          >
            <Network size={12} />
            Grafo
          </button>
          <button
            onClick={() => setView("tasks")}
            aria-pressed={view === "tasks"}
            className={`flex items-center gap-1.5 px-3 py-1.5 text-xs rounded-md transition-colors ${
              view === "tasks"
                ? "bg-primary text-bg font-medium"
                : "text-text-dim hover:text-text"
            }`}
          >
            <CheckSquare size={12} />
            Tareas
          </button>
        </div>

        {/* Search (only in graph view) */}
        {view === "graph" && (
          <div className="flex-1 relative max-w-xs">
            <Search size={13} className="absolute left-2.5 top-1/2 -translate-y-1/2 text-text-dim" />
            <input
              value={search}
              onChange={(e) => setSearch(e.target.value)}
              placeholder="Buscar notas…"
              aria-label="Buscar notas"
              className="w-full bg-bg border border-border rounded-lg pl-7 pr-3 py-1.5 text-xs text-text placeholder-dim focus:outline-none focus:border-warm/50"
            />
            {search && (
              <button
                onClick={() => setSearch("")}
                aria-label="Limpiar búsqueda"
                className="absolute right-2.5 top-1/2 -translate-y-1/2 text-text-dim hover:text-text"
              >
                <X size={11} />
              </button>
            )}
          </div>
        )}

        <div className="flex-1" />

        {/* Stats */}
        {view === "graph" && (
          <span className="text-xs text-text-dim">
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
            className="flex items-center gap-1.5 px-3 py-1.5 text-xs bg-primary hover:bg-primary/90 text-bg font-medium rounded-lg transition-colors"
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
          <div className="w-16 h-16 rounded-full bg-surface border border-border flex items-center justify-center">
            <Network size={28} className="text-warm" />
          </div>
          <div>
            <p className="text-text font-medium mb-1">Sin notas todavía</p>
            <p className="text-text-dim text-sm">
              Crea tu primera nota para comenzar a construir tu grafo de conocimiento
            </p>
          </div>
          <button
            onClick={() => {
              setEditingNote(null);
              setShowNoteModal(true);
            }}
            className="flex items-center gap-2 px-4 py-2 bg-primary hover:bg-primary/90 text-bg font-medium text-sm rounded-lg transition-colors"
          >
            <Plus size={14} />
            Crear primera nota
          </button>
        </div>
      ) : (
        /* Graph */
        <div className="flex-1 relative overflow-hidden">
          <GraphView
            notes={visibleNotes}
            edges={visibleEdges}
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
              isolated={isolate}
              onToggleIsolate={() => setIsolate((v) => !v)}
              onEdit={() => {
                setEditingNote(selectedNote);
                setShowNoteModal(true);
              }}
              onDelete={() => deleteNote(selectedNote.id)}
              onConnect={() => setShowConnectModal(true)}
              onDeleteEdge={deleteEdge}
              onClose={() => {
                setSelectedNote(null);
                setIsolate(false);
              }}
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
