import { describe, expect, it } from "vitest";
import type { GraphNode } from "@/lib/api";
import { rankMatches } from "./search";

const n = (id: string, label: string, kind: GraphNode["kind"], degree: number, names: string[] = []): GraphNode => ({
  id, label, kind, degree, names, fact_count: 1, needs_review: 0, path: null,
});

const nodes = [
  n("project:/w/gestor-api", "gestor-api", "project", 71),
  n("api core", "api-core", "entity", 41, ["API Core", "api-core"]),
  n("integrations api", "integrations-api", "entity", 18),
  n("user", "user", "user", 40, ["usuario"]),
];

describe("rankMatches", () => {
  it("prefiere lo que empieza por lo escrito antes que el nodo más conectado", () => {
    expect(rankMatches(nodes, "api").map((x) => x.id)).toEqual([
      "api core",
      "integrations api",
      "project:/w/gestor-api",
    ]);
  });

  it("el nombre exacto gana, también por alias", () => {
    expect(rankMatches(nodes, "API Core")[0].id).toBe("api core");
    expect(rankMatches(nodes, "usuario")[0].id).toBe("user");
    expect(rankMatches(nodes, "tú")[0].id).toBe("user");
  });

  it("vacío sin búsqueda", () => {
    expect(rankMatches(nodes, "  ")).toEqual([]);
  });
});
