/*
  Grafo de mentira para `npm run dev:mock`.

  Datos inventados (una tienda online, su API de pagos, un blog), con la misma
  forma que devuelve `crates/mnemos/src/graph.rs`. Nunca datos reales: este fichero
  va al repositorio. La lógica imita lo justo del backend —foco, proyecto, límite,
  documentos— para que la UI se pueda recorrer entera en un navegador.
*/
import type { EntityDetail, EntityFact, GraphEdge, GraphNode, GraphQuery, KnowledgeGraph } from "@/lib/api";

const ago = (d: number) => new Date(Date.now() - d * 86_400_000).toISOString();

const PROJECTS: Record<string, string> = {
  s1: "/home/ana/code/tienda-web",
  s2: "/home/ana/code/api-pagos",
  s3: "/home/ana/code/blog",
};

interface MockFact {
  id: string;
  s: string;
  p: string;
  o: string;
  session: keyof typeof PROJECTS | null;
  conf: number;
  days: number;
  review?: boolean;
}

let seq = 0;
const f = (s: string, p: string, o: string, session: MockFact["session"], conf = 0.8, days = 10, review = false): MockFact => ({
  id: `mf${++seq}`, s, p, o, session, conf, days, review,
});

const facts: MockFact[] = [
  f("usuario", "prefiere", "respuestas cortas en español", null, 0.95, 40),
  f("user", "usa", "TypeScript", "s1", 0.9, 30),
  f("usuario", "trabaja en", "tienda-web", "s1", 0.9, 25),
  f("Ana Ruiz", "es responsable de", "api-pagos", "s2", 0.85, 20),
  f("tienda-web", "usa", "Next.js", "s1", 0.9, 22),
  f("tienda-web", "llama a", "api-pagos", "s1", 0.88, 18),
  f("tienda-web", "se despliega en", "Vercel", "s1", 0.8, 15),
  f("tienda-web", "guarda sesiones en", "Redis", "s1", 0.7, 12),
  f("Next.js", "versión", "15", "s1", 0.6, 60, true),
  f("api-pagos", "usa", "Postgres", "s2", 0.9, 21),
  f("api-pagos", "integra", "Stripe", "s2", 0.92, 19),
  f("api-pagos", "corre en", "Docker", "s2", 0.8, 14),
  f("api-pagos", "publica eventos en", "Redis", "s2", 0.75, 9),
  f("API Pagos", "expone", "webhook /pagos/confirmar", "s2", 0.7, 8),
  f("Stripe", "envía", "webhooks firmados", "s2", 0.7, 7),
  f("Postgres", "versión", "16", "s2", 0.5, 90, true),
  f("Postgres", "tiene", "réplica de lectura", "s2", 0.6, 30),
  f("Docker", "se orquesta con", "Dokploy", "s2", 0.7, 11),
  f("Dokploy", "corre en", "Hetzner", "s2", 0.8, 11),
  f("blog", "usa", "Astro", "s3", 0.85, 5),
  f("blog", "se despliega en", "Vercel", "s3", 0.8, 4),
  f("blog", "enlaza a", "tienda-web", "s3", 0.6, 3),
  f("Astro", "genera", "páginas estáticas", "s3", 0.7, 3),
  f("Vercel", "plan", "Pro", "s1", 0.4, 120, true),
  f("Redis", "se aloja en", "Upstash", "s1", 0.7, 12),
  f("usuario", "decidió", "SQLite en vez de Postgres para el blog", "s3", 0.9, 2),
];

const docs = [
  { path: "/home/ana/code/tienda-web/README.md", text: "Tienda web en Next.js. Pagos vía api-pagos y Stripe. Sesiones en Redis." },
  { path: "/home/ana/code/api-pagos/docs/arquitectura.md", text: "La API de pagos guarda en Postgres, recibe webhooks de Stripe y se despliega con Dokploy." },
  { path: "/home/ana/code/blog/CLAUDE.md", text: "Blog en Astro, desplegado en Vercel." },
];

const USER_WORDS = new Set(["usuario", "user", "el usuario"]);
const aliases = new Map<string, string>(); // alias normalizado → canónico

const norm = (x: string) => x.trim().toLowerCase().split(/[\s_-]+/).filter(Boolean).join(" ");
const resolve = (x: string) => {
  const n = norm(x);
  if (USER_WORDS.has(n)) return "user";
  return aliases.get(n) ?? n;
};
const projectOf = (session: MockFact["session"]) => (session ? `project:${PROJECTS[session]}` : null);
const projectName = (id: string) => id.split("/").pop() ?? id;

export function mockGraph(q: GraphQuery = {}): KnowledgeGraph {
  const live = facts.filter((x) => (!q.as_of || new Date(ago(x.days)) <= new Date(q.as_of)) && (!q.project || projectOf(x.session) === q.project));
  const subjects = new Set(live.map((x) => resolve(x.s)));
  const nodes = new Map<string, GraphNode>();
  const edges = new Map<string, GraphEdge>();
  const node = (id: string, label: string, kind: GraphNode["kind"], path: string | null = null) => {
    if (!nodes.has(id)) nodes.set(id, { id, label, kind, fact_count: 0, degree: 0, names: [], needs_review: 0, path });
    return nodes.get(id)!;
  };
  let attributes = 0;
  for (const x of live) {
    const sid = resolve(x.s);
    const sn = node(sid, x.s, sid === "user" ? "user" : "entity");
    sn.fact_count++;
    if (x.review) sn.needs_review++;
    if (!sn.names.includes(x.s)) sn.names.push(x.s);
    const oid = resolve(x.o);
    if (subjects.has(oid) && oid !== sid) {
      const on = node(oid, x.o, oid === "user" ? "user" : "entity");
      on.fact_count++;
      const key = `rel|${sid}|${oid}`;
      const e = edges.get(key) ?? { id: key, source: sid, target: oid, kind: "relation" as const, labels: [], fact_ids: [] };
      if (!e.labels.includes(x.p)) e.labels.push(x.p);
      e.fact_ids.push(x.id);
      edges.set(key, e);
    } else {
      attributes++;
    }
    const pid = projectOf(x.session);
    if (pid) {
      node(pid, projectName(pid), "project", pid.slice(8)).fact_count++;
      const key = `men|${pid}|${sid}`;
      const e = edges.get(key) ?? { id: key, source: pid, target: sid, kind: "mentions" as const, labels: [], fact_ids: [] };
      e.fact_ids.push(x.id);
      edges.set(key, e);
    }
  }
  if (q.include_documents) {
    for (const d of docs) {
      const id = `doc:${d.path}`;
      node(id, d.path.split("/").pop()!, "document", d.path).fact_count = 1;
      const pid = `project:${Object.values(PROJECTS).find((p) => d.path.startsWith(p))}`;
      if (nodes.has(pid)) edges.set(`has|${pid}|${id}`, { id: `has|${pid}|${id}`, source: pid, target: id, kind: "contains", labels: [], fact_ids: [] });
      for (const n of [...nodes.values()]) {
        if (n.kind !== "entity" || n.label.length < 4) continue;
        if (new RegExp(`\\b${n.label.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}\\b`, "i").test(d.text)) {
          edges.set(`men|${id}|${n.id}`, { id: `men|${id}|${n.id}`, source: id, target: n.id, kind: "mentions", labels: [], fact_ids: [] });
        }
      }
    }
  }
  for (const n of nodes.values()) {
    if (n.names.length < 2) n.names = [];
  }
  for (const e of edges.values()) {
    nodes.get(e.source)!.degree++;
    nodes.get(e.target)!.degree++;
  }
  let keep = new Set(nodes.keys());
  if (q.focus) {
    const fid = q.focus.startsWith("project:") || q.focus.startsWith("doc:") ? q.focus : resolve(q.focus);
    if (nodes.has(fid)) {
      keep = new Set([fid]);
      for (const e of edges.values()) {
        if (e.source === fid) keep.add(e.target);
        if (e.target === fid) keep.add(e.source);
      }
    }
  }
  const outNodes = [...nodes.values()].filter((n) => keep.has(n.id));
  const outEdges = [...edges.values()].filter((e) => keep.has(e.source) && keep.has(e.target));
  return {
    nodes: outNodes,
    edges: outEdges,
    stats: {
      facts: live.length,
      entities: [...nodes.values()].filter((n) => n.kind === "entity" || n.kind === "user").length,
      projects: [...nodes.values()].filter((n) => n.kind === "project").length,
      relations: [...edges.values()].filter((e) => e.kind === "relation").length,
      attributes,
      documents: docs.length,
      hidden_nodes: nodes.size - keep.size,
      first_fact_at: ago(Math.max(...facts.map((x) => x.days))),
      last_fact_at: ago(Math.min(...facts.map((x) => x.days))),
    },
  };
}

export function mockEntity(rawId: string): EntityDetail | null {
  const id = rawId.startsWith("project:") ? rawId : resolve(rawId);
  const subjects = new Set(facts.map((x) => resolve(x.s)));
  const out: EntityFact[] = [];
  const names = new Set<string>();
  for (const x of facts) {
    const sid = resolve(x.s);
    const oid = resolve(x.o);
    const pid = projectOf(x.session);
    let direction: "out" | "in" | null = null;
    if (id.startsWith("project:")) direction = pid === id ? "out" : null;
    else if (sid === id) direction = "out";
    else if (oid === id && subjects.has(oid)) direction = "in";
    if (!direction) continue;
    if (direction === "out" && !id.startsWith("project:")) names.add(x.s);
    out.push({
      id: x.id,
      direction,
      subject: x.s,
      predicate: x.p,
      object: x.o,
      other: direction === "in" ? sid : subjects.has(oid) && oid !== sid ? oid : id.startsWith("project:") ? sid : null,
      confidence: x.conf,
      needs_review: Boolean(x.review),
      created_at: ago(x.days),
      updated_at: ago(x.days),
      provenance: {
        session_id: x.session,
        project: pid ? projectName(pid) : null,
        project_path: pid ? pid.slice(8) : null,
        agent: "consolidator",
        trust: 0.8,
        cited_episodes: 0,
      },
    });
  }
  if (out.length === 0) return null;
  out.sort((a, b) => Number(b.needs_review) - Number(a.needs_review));
  return {
    id,
    label: id.startsWith("project:") ? projectName(id) : [...names][0] ?? id,
    kind: id === "user" ? "user" : id.startsWith("project:") ? "project" : "entity",
    aliases: [...aliases.entries()].filter(([, c]) => c === id).map(([a]) => a),
    names: [...names],
    facts: out,
    projects: [...new Set(out.map((x) => x.provenance.project).filter((p): p is string => Boolean(p)))],
  };
}

export function mockMerge(alias: string, into: string): string {
  const a = norm(alias);
  const target = resolve(into);
  if (a === target) throw new Error(`«${a}» ya es esa entidad`);
  aliases.set(a, target);
  return target;
}

export function mockUnmerge(alias: string): boolean {
  return aliases.delete(norm(alias));
}

export function mockAliases() {
  return [...aliases.entries()].map(([alias, canonical]) => ({ alias, canonical, created_at: ago(0) }));
}

export function mockReview() {
  return facts
    .filter((x) => x.review)
    .map((x) => ({ id: x.id, subject: x.s, predicate: x.p, object: x.o, confidence: x.conf, source_agent: "consolidator", updated_at: ago(x.days) }));
}

export function mockConfirm(id: string) {
  const x = facts.find((y) => y.id === id);
  if (x) {
    x.review = false;
    x.conf = 1;
  }
}

export function mockForget(id: string) {
  const i = facts.findIndex((y) => y.id === id);
  if (i >= 0) facts.splice(i, 1);
}

export function mockSources() {
  return {
    clients: [
      { client: "claude-code", sessions: 42, facts: facts.length, last_seen: ago(0.2) },
      { client: "default", sessions: 1, facts: 0, last_seen: ago(30) },
    ],
    documents: docs.length,
    unattributed_facts: 3,
  };
}

/** Historia inventada: lo que se creyó y cambió. */
const history = [
  { subject: "Next.js", predicate: "versión", object: "14", days_from: 200, days_to: 60, reason: "replaced" },
  { subject: "tienda-web", predicate: "se despliega en", object: "Netlify", days_from: 120, days_to: 15, reason: "superseded" },
];

export function mockHistory(names: string[]) {
  const wanted = new Set(names.map(norm));
  return history
    .filter((h) => wanted.has(norm(h.subject)))
    .map((h, i) => ({
      id: `mh${i}`,
      fact_id: `mf-old-${i}`,
      subject: h.subject,
      predicate: h.predicate,
      object: h.object,
      confidence: 0.8,
      source_session: "s1",
      source_agent: "consolidator",
      valid_from: ago(h.days_from),
      valid_to: ago(h.days_to),
      reason: h.reason,
      superseded_by: null,
    }));
}

/** Una contradicción inventada: Postgres 16 frente a la versión vieja que se dijo. */
export function mockSuggestions() {
  const old = facts.find((x) => x.s === "Postgres" && x.p === "versión");
  if (!old) return [];
  return [{ old_id: old.id, by: { id: "mf-new-pg", subject: "Postgres", predicate: "se actualizó a", object: "17" } }];
}

export function mockSupersede(oldId: string) {
  mockForget(oldId);
}
