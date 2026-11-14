import { displayLabel, type GraphNode } from "@/lib/api";

/**
 * Resultados de búsqueda, de más a menos probable: nombre exacto, luego que empiece
 * por lo escrito, luego que lo contenga; a igualdad, entidades antes que proyectos y
 * documentos, y por último las más conectadas. Solo por conexiones, «api» elegía el
 * proyecto `gestor-api` antes que la entidad `api-core`.
 */
export function rankMatches(nodes: GraphNode[], search: string, max = 8): GraphNode[] {
  const q = search.trim().toLowerCase();
  if (!q) return [];
  const score = (n: GraphNode): number | null => {
    const names = [displayLabel(n), ...n.names].map((x) => x.toLowerCase());
    if (names.some((x) => x === q)) return 0;
    if (names.some((x) => x.startsWith(q))) return 1;
    if (names.some((x) => x.includes(q))) return 2;
    return null;
  };
  const kindOrder = { user: 0, entity: 0, project: 1, document: 2 } as const;
  return nodes
    .map((n) => ({ n, s: score(n) }))
    .filter((x): x is { n: GraphNode; s: number } => x.s !== null)
    .sort((a, b) => a.s - b.s || kindOrder[a.n.kind] - kindOrder[b.n.kind] || b.n.degree - a.n.degree)
    .slice(0, max)
    .map((x) => x.n);
}
