import { describe, expect, it } from "vitest";
import type { KnowledgeGraph } from "@/lib/api";
import { buildGraph, hslTokenToHex, neighborhood, nodeSize, type Palette } from "./model";

const palette: Palette = {
  user: "#0000ff",
  entity: "#aa00ff",
  project: "#ff8800",
  document: "#777777",
  relation: "#aa00ff",
  mention: "#333333",
};

const node = (id: string, kind: "user" | "entity" | "project" | "document", degree = 1) => ({
  id,
  label: id,
  kind,
  fact_count: 1,
  degree,
  names: [],
  needs_review: 0,
  path: null,
});

const data: KnowledgeGraph = {
  nodes: [node("user", "user", 2), node("api core", "entity", 3), node("postgres", "entity", 1), node("project:/w/tc", "project", 2)],
  edges: [
    { id: "rel|api core|postgres", source: "api core", target: "postgres", kind: "relation", labels: ["usa"], fact_ids: ["f1", "f2"] },
    { id: "men|project:/w/tc|api core", source: "project:/w/tc", target: "api core", kind: "mentions", labels: [], fact_ids: ["f1"] },
    { id: "rel|user|api core", source: "user", target: "api core", kind: "relation", labels: ["mantiene"], fact_ids: ["f3"] },
    // Arista hacia un nodo que no vino en la respuesta: se ignora, no revienta.
    { id: "rel|api core|fantasma", source: "api core", target: "fantasma", kind: "relation", labels: ["x"], fact_ids: ["f4"] },
  ],
  stats: { facts: 4, entities: 3, projects: 1, relations: 2, attributes: 0, documents: 0, hidden_nodes: 0, first_fact_at: null, last_fact_at: null },
};

describe("buildGraph", () => {
  it("colorea por tipo, llama «Tú» al usuario y distingue relaciones de menciones", () => {
    const g = buildGraph(data, palette, new Map(), 0);
    expect(g.order).toBe(4);
    expect(g.size).toBe(3);
    expect(g.getNodeAttribute("user", "label")).toBe("Tú");
    expect(g.getNodeAttribute("user", "color")).toBe(palette.user);
    expect(g.getNodeAttribute("project:/w/tc", "color")).toBe(palette.project);
    const rel = g.getEdgeAttributes("rel|api core|postgres");
    expect(rel.type).toBe("arrow");
    expect(rel.predicates).toEqual(["usa"]);
    expect(rel.factCount).toBe(2);
    expect(g.getEdgeAttributes("men|project:/w/tc|api core").type).toBe("line");
  });

  it("conserva las posiciones de la vista anterior", () => {
    const first = buildGraph(data, palette, new Map(), 50);
    const prev = new Map<string, { x: number; y: number }>();
    first.forEachNode((id, a) => prev.set(id, { x: a.x, y: a.y }));
    const again = buildGraph(data, palette, prev, 0);
    again.forEachNode((id, a) => {
      expect(a.x).toBe(prev.get(id)!.x);
      expect(a.y).toBe(prev.get(id)!.y);
    });
  });

  it("coloca a un nodo nuevo junto a un vecino que ya estaba", () => {
    const prev = new Map([
      ["api core", { x: 100, y: 100 }],
      ["user", { x: -100, y: -100 }],
      ["project:/w/tc", { x: 0, y: 0 }],
    ]);
    const g = buildGraph(data, palette, prev, 0);
    const p = g.getNodeAttributes("postgres");
    expect(Math.hypot(p.x - 100, p.y - 100)).toBeLessThan(10);
  });

  it("es determinista sin posiciones previas", () => {
    const a = buildGraph(data, palette, new Map(), 30);
    const b = buildGraph(data, palette, new Map(), 30);
    a.forEachNode((id, attrs) => {
      expect(b.getNodeAttribute(id, "x")).toBeCloseTo(attrs.x);
    });
  });

  it("el vecindario incluye al propio nodo y a sus vecinos en ambos sentidos", () => {
    const g = buildGraph(data, palette, new Map(), 0);
    expect([...neighborhood(g, "api core")].sort()).toEqual(["api core", "postgres", "project:/w/tc", "user"]);
    expect([...neighborhood(g, "nadie")]).toEqual(["nadie"]);
  });
});

describe("tamaños y colores", () => {
  it("crece con la raíz de las conexiones y tiene techo", () => {
    expect(nodeSize("entity", 0)).toBe(3);
    expect(nodeSize("entity", 100)).toBeGreaterThan(nodeSize("entity", 25));
    expect(nodeSize("project", 100000)).toBe(26);
  });

  it("traduce los tokens HSL de la app a hex para WebGL", () => {
    expect(hslTokenToHex("0 100% 50%")).toBe("#ff0000");
    expect(hslTokenToHex("240 100% 50%")).toBe("#0000ff");
    expect(hslTokenToHex(" 0 0% 100% ")).toBe("#ffffff");
    expect(hslTokenToHex("no es un color", "#123456")).toBe("#123456");
  });
});
