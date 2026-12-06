import Graph from "graphology";
import forceAtlas2 from "graphology-layout-forceatlas2";
import type { EdgeKind, KnowledgeGraph, NodeKind } from "@/lib/api";
import { displayLabel } from "@/lib/api";

/*
  De la respuesta del backend a un grafo de graphology listo para sigma.

  Puro y sin DOM: lo que se prueba aquí es lo que decide qué se ve —tamaños,
  colores, posiciones estables— sin tener que levantar WebGL en jsdom.
*/

export interface NodeAttrs {
  label: string;
  /** Lo ha colocado el usuario arrastrándolo: el layout no lo mueve. */
  fixed?: boolean;
  kind: NodeKind;
  x: number;
  y: number;
  size: number;
  color: string;
  degree: number;
  factCount: number;
  needsReview: number;
}

export interface EdgeAttrs {
  kind: EdgeKind;
  /** Predicados (`usa`, `depende de`): se enseñan solo al resaltar la arista. */
  predicates: string[];
  factCount: number;
  size: number;
  color: string;
  type: "arrow" | "line";
}

export type MnemosGraph = Graph<NodeAttrs, EdgeAttrs>;

/**
 * Colores por tipo de nodo, derivados del sistema de color de la app: el usuario
 * es Cold (identidad), las entidades Warm (hechos), los proyectos Hot (donde pasan
 * las sesiones) y los documentos, neutros. Se pasan resueltos porque sigma pinta en
 * WebGL y no entiende `var(--warm)`.
 */
export interface Palette {
  user: string;
  entity: string;
  project: string;
  document: string;
  relation: string;
  mention: string;
}

/** Tamaño por conexiones, con raíz: un nodo con 500 aristas no tapa el lienzo. */
export function nodeSize(kind: NodeKind, degree: number): number {
  const base = kind === "project" ? 5 : kind === "document" ? 2.5 : 3;
  return Math.min(base + Math.sqrt(degree) * 1.6, 26);
}

/** Posición inicial determinista: el mismo id cae siempre en el mismo sitio. */
function seedPosition(id: string): { x: number; y: number } {
  let h = 2166136261;
  for (let i = 0; i < id.length; i++) {
    h ^= id.charCodeAt(i);
    h = Math.imul(h, 16777619);
  }
  const angle = ((h >>> 0) % 3600) / 3600 * Math.PI * 2;
  const radius = 50 + ((h >>> 12) % 50);
  return { x: Math.cos(angle) * radius, y: Math.sin(angle) * radius };
}

/**
 * Construye el grafo. `previous` son las posiciones de la vista anterior: un nodo
 * que ya estaba no salta de sitio al refrescar o al cambiar de filtro; los nuevos
 * nacen junto a un vecino que ya tenga posición.
 */
export function buildGraph(
  data: KnowledgeGraph,
  palette: Palette,
  previous: Map<string, { x: number; y: number }> = new Map(),
  layoutIterations = 120
): MnemosGraph {
  const g: MnemosGraph = new Graph({ type: "directed", multi: false, allowSelfLoops: false });

  for (const n of data.nodes) {
    g.addNode(n.id, {
      label: displayLabel(n),
      kind: n.kind,
      ...(previous.get(n.id) ?? seedPosition(n.id)),
      size: nodeSize(n.kind, n.degree),
      color: palette[n.kind],
      degree: n.degree,
      factCount: n.fact_count,
      needsReview: n.needs_review,
    });
  }

  for (const e of data.edges) {
    if (!g.hasNode(e.source) || !g.hasNode(e.target) || g.hasEdge(e.source, e.target)) continue;
    const relation = e.kind === "relation";
    g.addEdgeWithKey(e.id, e.source, e.target, {
      kind: e.kind,
      predicates: e.labels,
      factCount: e.fact_ids.length,
      size: relation ? Math.min(1 + Math.log2(e.fact_ids.length + 1), 4) : 0.6,
      color: relation ? palette.relation : palette.mention,
      type: relation ? "arrow" : "line",
    });
  }

  // Los nuevos nacen junto a un vecino conocido, no en un punto al azar.
  if (previous.size > 0) {
    g.forEachNode((id) => {
      if (previous.has(id)) return;
      const anchor = g.neighbors(id).find((nb) => previous.has(nb));
      if (!anchor) return;
      const p = previous.get(anchor)!;
      const s = seedPosition(id);
      g.mergeNodeAttributes(id, { x: p.x + s.x / 20, y: p.y + s.y / 20 });
    });
  }

  if (g.order > 1 && layoutIterations > 0) {
    // Con posiciones previas se asienta poco: lo justo para colocar a los nuevos
    // sin reordenar lo que el usuario ya tenía delante.
    const iterations = previous.size > 0 ? Math.round(layoutIterations / 3) : layoutIterations;
    forceAtlas2.assign(g, { iterations, settings: layoutSettings(g) });
  }
  return g;
}

/** Ajustes de ForceAtlas2, los mismos para el cálculo inicial y la animación. */
export function layoutSettings(g: MnemosGraph) {
  return {
    ...forceAtlas2.inferSettings(g),
    // Los hubs (proyectos) empujan hacia fuera en vez de comerse el centro.
    outboundAttractionDistribution: true,
    barnesHutOptimize: g.order > 300,
    adjustSizes: false,
  };
}

/** Unas pocas iteraciones del layout sobre el grafo vivo: un fotograma de animación. */
export function layoutStep(g: MnemosGraph, iterations = 2): void {
  if (g.order > 1) forceAtlas2.assign(g, { iterations, settings: layoutSettings(g) });
}

/** Vecinos de un nodo, para resaltar. */
export function neighborhood(g: MnemosGraph, id: string): Set<string> {
  const out = new Set<string>([id]);
  if (!g.hasNode(id)) return out;
  g.forEachNeighbor(id, (nb) => out.add(nb));
  return out;
}

/** `260 79% 71%` (formato de los tokens) → `#rrggbb`, que es lo que entiende sigma. */
export function hslTokenToHex(token: string, fallback = "#a78bfa"): string {
  const m = token.trim().match(/^(-?[\d.]+)\s+([\d.]+)%\s+([\d.]+)%$/);
  if (!m) return fallback;
  const h = Number(m[1]) / 360;
  const s = Number(m[2]) / 100;
  const l = Number(m[3]) / 100;
  const hue = (p: number, q: number, t: number) => {
    if (t < 0) t += 1;
    if (t > 1) t -= 1;
    if (t < 1 / 6) return p + (q - p) * 6 * t;
    if (t < 1 / 2) return q;
    if (t < 2 / 3) return p + (q - p) * (2 / 3 - t) * 6;
    return p;
  };
  let r: number, gg: number, b: number;
  if (s === 0) {
    r = gg = b = l;
  } else {
    const q = l < 0.5 ? l * (1 + s) : l + s - l * s;
    const p = 2 * l - q;
    r = hue(p, q, h + 1 / 3);
    gg = hue(p, q, h);
    b = hue(p, q, h - 1 / 3);
  }
  const hex = (v: number) => Math.round(v * 255).toString(16).padStart(2, "0");
  return `#${hex(r)}${hex(gg)}${hex(b)}`;
}

/** Lee la paleta de los tokens CSS en vivo (cambia con el tema). */
export function readPalette(el: Element = document.documentElement): Palette {
  const css = getComputedStyle(el);
  const tok = (name: string, fb: string) => hslTokenToHex(css.getPropertyValue(`--${name}`), fb);
  return {
    user: tok("cold", "#7aa2f7"),
    entity: tok("warm", "#a78bfa"),
    project: tok("hot", "#f5a97f"),
    document: tok("text-dim", "#6b6f86"),
    relation: tok("warm", "#a78bfa"),
    mention: tok("border-strong", "#3b3d52"),
  };
}
