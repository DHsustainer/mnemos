import { invoke } from "@tauri-apps/api/core";

/*
  Contrato con el backend de Tauri para el grafo de conocimiento.

  Los tipos espejan `crates/mnemos/src/graph.rs` campo a campo. Si allí cambia un
  nombre, aquí tiene que cambiar el mismo día: Tauri serializa con serde y un campo
  renombrado llega como `undefined` sin ningún error.
*/

export type NodeKind = "user" | "entity" | "project" | "document";
export type EdgeKind = "relation" | "mentions" | "contains";

export interface GraphNode {
  id: string;
  label: string;
  kind: NodeKind;
  fact_count: number;
  /** Aristas en el grafo completo, no solo en lo devuelto. */
  degree: number;
  /** Nombres con los que aparece en los hechos, si son más de uno. */
  names: string[];
  needs_review: number;
  path: string | null;
}

export interface GraphEdge {
  id: string;
  source: string;
  target: string;
  kind: EdgeKind;
  labels: string[];
  fact_ids: string[];
}

export interface GraphStats {
  facts: number;
  entities: number;
  projects: number;
  relations: number;
  attributes: number;
  documents: number;
  hidden_nodes: number;
  first_fact_at: string | null;
  last_fact_at: string | null;
}

export interface KnowledgeGraph {
  nodes: GraphNode[];
  edges: GraphEdge[];
  stats: GraphStats;
}

export interface GraphQuery {
  project?: string | null;
  /** RFC 3339. Lo que Mnemos sabía en esa fecha. */
  as_of?: string | null;
  focus?: string | null;
  limit?: number;
  min_confidence?: number | null;
  include_documents?: boolean;
}

export interface Provenance {
  session_id: string | null;
  project: string | null;
  project_path: string | null;
  agent: string;
  trust: number;
  cited_episodes: number;
}

export interface EntityFact {
  id: string;
  direction: "out" | "in";
  subject: string;
  predicate: string;
  object: string;
  /** El otro extremo, si es una entidad: se puede navegar a él. */
  other: string | null;
  confidence: number;
  needs_review: boolean;
  created_at: string;
  updated_at: string;
  provenance: Provenance;
}

export interface EntityDetail {
  id: string;
  label: string;
  kind: NodeKind;
  aliases: string[];
  names: string[];
  facts: EntityFact[];
  projects: string[];
}

/** Una versión de un hecho que dejó de ser verdad. */
export interface HistoricFact {
  id: string;
  fact_id: string;
  subject: string;
  predicate: string;
  object: string;
  confidence: number;
  source_session?: string | null;
  source_agent: string;
  valid_from: string;
  valid_to: string;
  /** `replaced`: cambió de valor. `superseded`: otro hecho lo dejó obsoleto. */
  reason: "replaced" | "superseded" | string;
  superseded_by?: string | null;
}

/** El juez cree que `by` contradice al hecho `old_id`; la persona decide. */
export interface SupersessionSuggestion {
  old_id: string;
  by: { id: string; subject: string; predicate: string; object: string };
}

export interface EntityAlias {
  alias: string;
  canonical: string;
  created_at: string;
}

export interface ReviewFact {
  id: string;
  subject: string;
  predicate: string;
  object: string;
  confidence: number;
  source_session?: string | null;
  source_agent: string;
  updated_at: string;
}

export interface SourceContribution {
  client: string;
  sessions: number;
  facts: number;
  last_seen: string | null;
}

export interface MemorySources {
  clients: SourceContribution[];
  documents: number;
  unattributed_facts: number;
}

export const api = {
  graph: (query: GraphQuery) => invoke<KnowledgeGraph>("graph_query", { query }),
  entity: (id: string) => invoke<EntityDetail | null>("entity_detail", { id }),
  history: (names: string[]) => invoke<HistoricFact[]>("entity_history", { names }),
  merge: (alias: string, into: string) => invoke<string>("entity_merge", { alias, into }),
  unmerge: (alias: string) => invoke<boolean>("entity_unmerge", { alias }),
  aliases: () => invoke<EntityAlias[]>("entity_aliases"),
  review: () => invoke<ReviewFact[]>("facts_review"),
  confirmFact: (id: string) => invoke<void>("fact_confirm", { id }),
  suggestions: () => invoke<SupersessionSuggestion[]>("supersession_suggestions"),
  supersede: (oldId: string, newId: string) => invoke<void>("fact_supersede", { oldId, newId }),
  forgetFact: (id: string) => invoke<void>("forget_fact", { id }),
  sources: () => invoke<MemorySources>("memory_sources"),
};

/** El nodo del usuario: los hechos lo llaman `user`, `usuario`… y aquí es «Tú». */
export const USER_ID = "user";

export function displayLabel(n: Pick<GraphNode, "id" | "label" | "kind">): string {
  return n.kind === "user" ? "Tú" : n.label;
}
