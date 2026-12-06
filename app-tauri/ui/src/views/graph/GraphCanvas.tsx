import { useEffect, useRef } from "react";
import Sigma from "sigma";
import type { KnowledgeGraph } from "@/lib/api";
import {
  buildGraph,
  layoutStep,
  neighborhood,
  readPalette,
  type EdgeAttrs,
  type MnemosGraph,
  type NodeAttrs,
} from "./model";

/*
  El lienzo del grafo, sobre sigma (WebGL).

  Qué se ve y cuándo:
  - Sin nada seleccionado, todo a la vista, con etiqueta solo en los nodos grandes.
  - Al pasar por un nodo o seleccionarlo, se apaga lo que no es su vecindario y sus
    aristas enseñan los predicados (`usa`, `depende de`). Las conexiones de una cosa
    se leen sin tener que adivinar por qué dos puntos están cerca.
  - Los nodos se arrastran. El que se suelta se queda clavado donde se dejó, y el resto
    se reacomoda alrededor: el layout sigue vivo unos instantes tras cada cambio.
*/

/** Fotogramas de layout al llegar datos nuevos y al soltar un nodo arrastrado. */
const SETTLE_FRAMES = { initial: 150, refresh: 45, afterDrag: 60 };

interface Props {
  data: KnowledgeGraph;
  selected: string | null;
  onSelect: (id: string | null) => void;
  /** Doble clic: recentrar el grafo en ese nodo (consulta con `focus`). */
  onFocus: (id: string) => void;
}

/** Etiqueta al pasar el ratón: sobre la superficie oscura, no la caja blanca de serie. */
function drawHover(
  ctx: CanvasRenderingContext2D,
  data: { x: number; y: number; size: number; label: string | null },
  settings: { labelSize: number; labelFont: string; labelWeight: string }
) {
  if (!data.label) return;
  const size = settings.labelSize;
  ctx.font = `${settings.labelWeight} ${size}px ${settings.labelFont}`;
  const w = ctx.measureText(data.label).width;
  const pad = 5;
  const x = data.x + data.size + 4;
  const y = data.y;
  ctx.fillStyle = "rgba(20, 20, 32, 0.92)";
  ctx.beginPath();
  ctx.roundRect(x - pad, y - size / 2 - pad, w + pad * 2, size + pad * 2, 5);
  ctx.fill();
  ctx.fillStyle = "#e9eaf5";
  ctx.fillText(data.label, x, y + size / 3);
}

export default function GraphCanvas({ data, selected, onSelect, onFocus }: Props) {
  const container = useRef<HTMLDivElement>(null);
  const sigma = useRef<Sigma<NodeAttrs, EdgeAttrs> | null>(null);
  const graph = useRef<MnemosGraph | null>(null);
  const positions = useRef(new Map<string, { x: number; y: number }>());
  const hovered = useRef<string | null>(null);
  // Si la selección viene de un clic en el lienzo, el nodo ya está a la vista bajo el
  // cursor: mover la cámara ahí haría que el segundo clic de un doble clic fallara.
  const fromCanvas = useRef(false);
  const selectedRef = useRef<string | null>(selected);
  // Layout animado: un bucle de requestAnimationFrame que da unas iteraciones por
  // fotograma. En el hilo principal y no en un worker porque la CSP de Tauri no permite
  // workers desde `blob:`, que es como los crea graphology; con unos cientos de nodos
  // cada fotograma cuesta en torno a un milisegundo.
  const anim = useRef<{ frame: number | null; remaining: number }>({ frame: null, remaining: 0 });
  const dragging = useRef<{ node: string; moved: boolean } | null>(null);
  // Tras arrastrar, sigma también emite el clic al soltar: no debe abrir la ficha.
  const swallowClick = useRef(false);
  // Lo que el usuario colocó a mano sobrevive a un refresco de datos.
  const pinned = useRef(new Set<string>());
  // Los callbacks cambian en cada render del padre; sigma se crea una vez.
  const handlers = useRef({ onSelect, onFocus });
  handlers.current = { onSelect, onFocus };

  const animate = (frames: number) => {
    anim.current.remaining = Math.max(anim.current.remaining, frames);
    if (anim.current.frame !== null) return;
    const tick = () => {
      const g = graph.current;
      if (!g || (anim.current.remaining <= 0 && !dragging.current)) {
        anim.current = { frame: null, remaining: 0 };
        return;
      }
      layoutStep(g, 1);
      anim.current.remaining -= 1;
      anim.current.frame = requestAnimationFrame(tick);
    };
    anim.current.frame = requestAnimationFrame(tick);
  };

  // Montaje: una instancia de sigma para toda la vida del componente.
  useEffect(() => {
    if (!container.current) return;
    const palette = readPalette();
    const g = buildGraph({ nodes: [], edges: [], stats: emptyStats }, palette);
    graph.current = g;

    const renderer = new Sigma(g, container.current, {
      // El grafo sigue montado mientras se ven otras vistas (para no perder la posición
      // de los nodos), y oculto mide 0 de ancho. Sin esto sigma lanzaba «Container has no
      // width» en cada fotograma mientras otra vista estaba abierta.
      allowInvalidContainer: true,
      renderEdgeLabels: true,
      enableEdgeEvents: false,
      zIndex: true,
      labelFont: "Inter, system-ui, sans-serif",
      labelSize: 12,
      labelWeight: "500",
      labelColor: { color: "#c9cbe0" },
      edgeLabelFont: "Inter, system-ui, sans-serif",
      edgeLabelSize: 11,
      edgeLabelColor: { color: "#9fa3c0" },
      // Etiqueta en todo nodo que se vea con un tamaño mínimo; la rejilla de densidad
      // evita que se pisen cuando hay muchos.
      labelRenderedSizeThreshold: 5,
      labelDensity: 0.8,
      labelGridCellSize: 90,
      defaultDrawNodeHover: drawHover,
      minCameraRatio: 0.05,
      maxCameraRatio: 4,
      stagePadding: 40,
      nodeReducer: (node, attrs) => {
        const focus = hovered.current ?? selectedRef.current;
        const gr = graph.current;
        if (!focus || !gr || !gr.hasNode(focus)) return attrs;
        const near = neighborhood(gr, focus);
        if (!near.has(node)) {
          return { ...attrs, color: "#2a2b3d", label: null, zIndex: 0 };
        }
        return {
          ...attrs,
          forceLabel: true,
          zIndex: node === focus ? 2 : 1,
          highlighted: node === selectedRef.current,
        };
      },
      edgeReducer: (edge, attrs) => {
        const focus = hovered.current ?? selectedRef.current;
        const gr = graph.current;
        if (!focus || !gr || !gr.hasNode(focus)) return { ...attrs, label: null };
        const [s, t] = gr.extremities(edge);
        if (s !== focus && t !== focus) return { ...attrs, hidden: true };
        // Los predicados solo en las aristas del nodo enfocado: es lo que responde
        // «¿cómo se relaciona esto con aquello?».
        const label = attrs.predicates.length > 0 ? attrs.predicates.slice(0, 3).join(" · ") : null;
        return { ...attrs, label, forceLabel: Boolean(label), zIndex: 1, size: attrs.size + 0.6 };
      },
    });
    sigma.current = renderer;

    renderer.on("enterNode", ({ node }) => {
      hovered.current = node;
      container.current?.style.setProperty("cursor", "pointer");
      renderer.refresh({ skipIndexation: true });
    });
    renderer.on("leaveNode", () => {
      hovered.current = null;
      container.current?.style.removeProperty("cursor");
      renderer.refresh({ skipIndexation: true });
    });
    renderer.on("clickNode", ({ node }) => {
      if (swallowClick.current) {
        swallowClick.current = false;
        return;
      }
      fromCanvas.current = true;
      handlers.current.onSelect(node);
    });

    // Arrastrar: pulsar en un nodo, mover, soltar.
    renderer.on("downNode", ({ node }) => {
      dragging.current = { node, moved: false };
      swallowClick.current = false;
      // Sin caja fija, sigma reencuadra el grafo en cuanto un nodo sale del borde y
      // todo el lienzo «salta» bajo el cursor.
      if (!renderer.getCustomBBox()) renderer.setCustomBBox(renderer.getBBox());
    });
    renderer.on("moveBody", ({ event }) => {
      const d = dragging.current;
      const g = graph.current;
      if (!d || !g || !g.hasNode(d.node)) return;
      const pos = renderer.viewportToGraph(event);
      g.mergeNodeAttributes(d.node, { x: pos.x, y: pos.y, fixed: true });
      if (!d.moved) {
        d.moved = true;
        pinned.current.add(d.node);
        container.current?.style.setProperty("cursor", "grabbing");
        animate(1);
      }
      // Mover el nodo, no la cámara.
      event.preventSigmaDefault();
      event.original.preventDefault();
      event.original.stopPropagation();
    });
    const endDrag = () => {
      const d = dragging.current;
      if (!d) return;
      dragging.current = null;
      container.current?.style.removeProperty("cursor");
      if (d.moved) {
        swallowClick.current = true;
        animate(SETTLE_FRAMES.afterDrag);
      }
    };
    renderer.on("upNode", endDrag);
    renderer.on("upStage", endDrag);
    // Soltar fuera del lienzo también termina el arrastre.
    window.addEventListener("mouseup", endDrag);
    renderer.on("doubleClickNode", ({ node, preventSigmaDefault }) => {
      // Centrar el grafo, no acercar la cámara además.
      preventSigmaDefault();
      handlers.current.onFocus(node);
    });
    renderer.on("clickStage", () => handlers.current.onSelect(null));

    return () => {
      window.removeEventListener("mouseup", endDrag);
      if (anim.current.frame !== null) cancelAnimationFrame(anim.current.frame);
      anim.current = { frame: null, remaining: 0 };
      renderer.kill();
      sigma.current = null;
    };
    // `animate` solo toca refs: no hace falta recrear sigma cuando cambia.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // Datos nuevos: se reconstruye el grafo conservando posiciones (las que dejó el layout
  // animado y las que el usuario fijó a mano) y se deja asentar en vivo.
  useEffect(() => {
    const renderer = sigma.current;
    if (!renderer) return;
    graph.current?.forEachNode((id, a) => positions.current.set(id, { x: a.x, y: a.y }));
    const first = positions.current.size === 0;
    // Un arranque corto síncrono para no enseñar una nube aleatoria; el resto, animado.
    const g = buildGraph(data, readPalette(), positions.current, first ? 40 : 0);
    g.forEachNode((id) => {
      if (pinned.current.has(id)) g.setNodeAttribute(id, "fixed", true);
    });
    graph.current = g;
    renderer.setCustomBBox(null);
    renderer.setGraph(g);
    renderer.getCamera().animatedReset({ duration: 300 });
    animate(first ? SETTLE_FRAMES.initial : SETTLE_FRAMES.refresh);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [data]);

  // Selección: resalta y lleva la cámara al nodo.
  useEffect(() => {
    selectedRef.current = selected;
    const renderer = sigma.current;
    if (!renderer) return;
    renderer.refresh({ skipIndexation: true });
    const skipCamera = fromCanvas.current;
    fromCanvas.current = false;
    if (!skipCamera && selected && graph.current?.hasNode(selected)) {
      // Encuadra el nodo con todo su vecindario: ver la entidad sin ver con qué se
      // conecta no sirve de nada.
      const pts = [...neighborhood(graph.current, selected)]
        .map((id) => renderer.getNodeDisplayData(id))
        .filter((p): p is NonNullable<typeof p> => Boolean(p));
      if (pts.length > 0) {
        const xs = pts.map((p) => p.x);
        const ys = pts.map((p) => p.y);
        const [minX, maxX, minY, maxY] = [Math.min(...xs), Math.max(...xs), Math.min(...ys), Math.max(...ys)];
        const span = Math.max(maxX - minX, maxY - minY);
        renderer.getCamera().animate(
          { x: (minX + maxX) / 2, y: (minY + maxY) / 2, ratio: Math.min(Math.max(span * 1.35, 0.12), 1.2) },
          { duration: 400 }
        );
      }
    }
  }, [selected]);

  return (
    <div
      ref={container}
      className="h-full w-full"
      role="img"
      aria-label={`Grafo de conocimiento: ${data.nodes.length} nodos y ${data.edges.length} conexiones. La ficha de cada nodo es accesible desde la búsqueda.`}
    />
  );
}

const emptyStats = {
  facts: 0,
  entities: 0,
  projects: 0,
  relations: 0,
  attributes: 0,
  documents: 0,
  hidden_nodes: 0,
  first_fact_at: null,
  last_fact_at: null,
};
