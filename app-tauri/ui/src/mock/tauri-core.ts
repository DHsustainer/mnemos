/*
  Backend de mentira para ver la UI en un navegador normal.

  La app real solo vive dentro de Tauri: cada `invoke` es IPC a Rust y fuera de la
  ventana nativa no hay nada al otro lado. Eso hace imposible mirar una pantalla
  en Chrome, sacar una captura, o enseñar el diseño sin compilar 60 MB de binario.
  `npm run dev:mock` alias-a `@tauri-apps/api/core` y `/event` a estos ficheros:
  datos de ejemplo, latencias pequeñas, y un chat que "escribe" solo.

  No es un test ni sustituye al backend: es un escaparate. Si un comando nuevo no
  está aquí, `invoke` lanza — que se vea, en vez de una pantalla en blanco.
*/
import { emit } from "./tauri-event";
import { mockAliases, mockConfirm, mockEntity, mockForget, mockGraph, mockMerge, mockReview, mockSources, mockUnmerge, mockHistory, mockSuggestions, mockSupersede } from "./graph";

const delay = (ms: number) => new Promise((r) => setTimeout(r, ms));
const now = () => new Date().toISOString();
const ago = (h: number) => new Date(Date.now() - h * 3600_000).toISOString();

const core = [
  { id: "c1", category: "identity", content: "El usuario es Daniel, desarrollador. Trabaja sobre todo en Rust y TypeScript.", importance: 0.95, created_at: ago(400), updated_at: ago(20), source_agent: "claude-code", trust_level: 1 },
  { id: "c2", category: "preferences", content: "Prefiere respuestas cortas, en español, y que se le diga cuando algo no se ha verificado.", importance: 0.9, created_at: ago(300), updated_at: ago(48), source_agent: "mcp:remember", trust_level: 1 },
  { id: "c3", category: "projects", content: "Mnemos: motor de memoria persistente para agentes de IA. Un binario, SQLite, MCP.", importance: 0.85, created_at: ago(200), updated_at: ago(2), source_agent: "consolidator", trust_level: 0.9 },
];
const facts = [
  { id: "f1", subject: "Daniel", predicate: "usa", object: "Ubuntu con GNOME en Wayland", confidence: 0.92, source_episodes: [], created_at: ago(90), updated_at: ago(5), source_agent: "consolidator", trust_level: 0.9, needs_review: false },
  { id: "f2", subject: "Mnemos", predicate: "expone", object: "22 herramientas MCP por defecto", confidence: 0.8, source_episodes: [], created_at: ago(70), updated_at: ago(30), source_agent: "consolidator", trust_level: 0.9, needs_review: false },
  { id: "f3", subject: "Daniel", predicate: "quiere", object: "que la app funcione con cualquier IA", confidence: 0.28, source_episodes: [], created_at: ago(500), updated_at: ago(480), source_agent: "consolidator", trust_level: 0.7, needs_review: true },
];
const episodes = [
  { id: "e1", session_id: "default", role: "user", content: "¿Qué sabes de mí?", created_at: ago(1.2) },
  { id: "e2", session_id: "default", role: "assistant", content: "Eres Daniel, programas en Rust y TypeScript, y prefieres respuestas cortas en español.", created_at: ago(1.19) },
  { id: "e3", session_id: "default", role: "user", content: "Recuerda que hoy empecé el panel Conectar de Mnemos.", created_at: ago(0.5) },
  { id: "e4", session_id: "default", role: "assistant", content: "Anotado: hoy empezaste el panel **Conectar** de Mnemos.", created_at: ago(0.49) },
];
const sessions = [
  { id: "default", label: null, started_at: ago(400) },
  { id: "trabajo", label: "Cosas del curro", started_at: ago(100) },
  { id: "diario-2026-09", label: "Diario", started_at: ago(30) },
];
const installedSkills = [
  { id: "code-review", version: "1.2.0", description: "Revisa diffs con foco en bugs y simplificación.", tags: ["dev", "review"], trust: "verified" },
  { id: "daily-journal", version: "0.4.1", description: "Plantilla de diario y resumen del día.", tags: ["writing"], trust: "community" },
];
const registry = [
  ...installedSkills,
  { id: "spanish-copy", version: "2.0.0", description: "Redacción en español neutro para producto.", tags: ["writing", "es"] },
  { id: "rust-idioms", version: "0.9.0", description: "Patrones idiomáticos de Rust y revisión de unsafe.", tags: ["dev", "rust"] },
];
let activeSkills = [{ session_id: "default", skill_id: "code-review", activated_at: ago(3) }];
const notes = [
  { id: "n1", title: "Mnemos — arquitectura", content: "Hot / Warm / Cold. MCP + REST.", tags: ["mnemos", "arquitectura"], created_at: ago(200) },
  { id: "n2", title: "Panel Conectar", content: "Un botón por cliente. HTTP en proceso.", tags: ["mnemos", "ui"], created_at: ago(2) },
  { id: "n3", title: "2026-09-03", content: "Daily.", tags: ["daily"], created_at: ago(1) },
];
const edges = [
  { id: "g1", from_id: "n2", to_id: "n1", relation: "part_of" },
  { id: "g2", from_id: "n3", to_id: "n2", relation: "mentions" },
];
let tasks = [
  { id: "t1", title: "Rehacer Memory pane con el sistema de diseño", status: "done", priority: 1, created_at: ago(5) },
  { id: "t2", title: "Probar Cursor por HTTP", status: "pending", priority: 2, created_at: ago(1) },
];
const clients = [
  { id: "claude-code", name: "Claude Code", blurb: "CLI de Anthropic. Ámbito usuario (~/.claude.json).", supports_remote: true, config_path: "/home/daniel/.claude.json", app_present: true, installed: true, installed_as: "local" },
  { id: "cursor", name: "Cursor", blurb: "Editor con IA. Ámbito global (~/.cursor/mcp.json).", supports_remote: true, config_path: "/home/daniel/.cursor/mcp.json", app_present: true, installed: false, installed_as: null },
  { id: "codex", name: "Codex CLI", blurb: "CLI de OpenAI (~/.codex/config.toml).", supports_remote: true, config_path: "/home/daniel/.codex/config.toml", app_present: true, installed: true, installed_as: "remote" },
  { id: "gemini", name: "Gemini CLI", blurb: "CLI de Google (~/.gemini/settings.json).", supports_remote: true, config_path: "/home/daniel/.gemini/settings.json", app_present: false, installed: false, installed_as: null },
  { id: "opencode", name: "OpenCode", blurb: "Agente de terminal open source.", supports_remote: true, config_path: "/home/daniel/.config/opencode/opencode.json", app_present: true, installed: false, installed_as: null },
  { id: "vscode", name: "VS Code", blurb: "Copilot Chat en modo agente (mcp.json de usuario).", supports_remote: true, config_path: "/home/daniel/.config/Code/User/mcp.json", app_present: false, installed: false, installed_as: null },
  { id: "zed", name: "Zed", blurb: "Editor. Solo por proceso local.", supports_remote: false, config_path: "/home/daniel/.config/zed/settings.json", app_present: false, installed: false, installed_as: null },
  { id: "claude-desktop", name: "Claude Desktop", blurb: "App de escritorio de Anthropic.", supports_remote: false, config_path: "/home/daniel/.config/Claude/claude_desktop_config.json", app_present: false, installed: false, installed_as: null },
  { id: "windsurf", name: "Windsurf", blurb: "Editor de Codeium.", supports_remote: true, config_path: "/home/daniel/.codeium/windsurf/mcp_config.json", app_present: false, installed: false, installed_as: null },
];
let http = { running: false, host: "127.0.0.1", port: 3001, url: null as string | null, api_key: null as string | null, autostart: false };
let config: Record<string, unknown> = {
  identity: "Mnemos",
  llm: { default: "anthropic/claude-sonnet-4-6", fallback: "ollama/llama3.1", providers: { anthropic: { api_key_env: "ANTHROPIC_API_KEY" }, ollama: { base_url: "http://localhost:11434" } } },
  consolidation_model: "ollama/llama3.1",
  local_llm: { enabled: false },
  embedder: { kind: "fastembed" },
  mnemos: { data_dir: "/home/daniel/.mnemos/mnemos" },
  http_port: 3001,
  http_autostart: false,
};

function page<T>(items: T[], limit = 25, offset = 0) {
  return { items: items.slice(offset, offset + limit), total: items.length, offset, limit };
}

function injected<T = unknown>(key: string): T | undefined {
  return (globalThis as Record<string, unknown>)[key] as T | undefined;
}

export async function invoke<T>(cmd: string, args: Record<string, any> = {}): Promise<T> {
  await delay(120);
  const r = (v: unknown) => v as T;
  switch (cmd) {
    case "boot": return r("booted");
    case "config_path": return r("/home/daniel/.mnemos/config.yaml");
    case "degradations": return r([
      { id: "unencrypted", severity: "risk", what: "La base no está cifrada", why: "No hay encryption_key en el config", fix: "mnemos key generate y añádela al config" },
    ]);
    case "memory_stats": return r({ facts: facts.length, core_memories: core.length, episodes: episodes.length, brain_notes: notes.length, vector_items: facts.length + core.length });
    case "recent_memory": return r(page([...episodes].reverse(), args.limit, args.offset ?? 0));
    case "list_facts": return r(page(facts, args.limit, args.offset ?? 0));
    case "list_core": return r(page(core, args.limit, args.offset ?? 0));
    case "remember": core.unshift({ id: `c${Date.now()}`, category: args.category, content: args.content, importance: args.importance, created_at: now(), updated_at: now(), source_agent: "desktop", trust_level: 1 }); return r(null);
    case "forget_fact": { const i = facts.findIndex((f) => f.id === args.id); if (i >= 0) facts.splice(i, 1); mockForget(args.id); return r(null); }
    // Un navegador de pruebas puede inyectar un grafo propio (`window.__MNEMOS_GRAPH__`) para
    // ver la UI con una densidad realista sin que esos datos entren nunca en el repo.
    case "graph_query": await delay(120); return r(injected("__MNEMOS_GRAPH__") ?? mockGraph(args.query ?? {}));
    case "entity_detail": return r(injected<Record<string, unknown>>("__MNEMOS_ENTITIES__")?.[args.id] ?? mockEntity(args.id));
    case "entity_merge": return r(mockMerge(args.alias, args.into));
    case "entity_unmerge": return r(mockUnmerge(args.alias));
    case "entity_aliases": return r(mockAliases());
    case "entity_history": return r(mockHistory(args.names ?? []));
    case "supersession_suggestions": return r(mockSuggestions());
    case "fact_supersede": return r(mockSupersede(args.oldId));
    case "facts_review": return r(mockReview());
    case "fact_confirm": mockConfirm(args.id); return r(null);
    case "memory_sources": return r(mockSources());
    case "forget_core": { const i = core.findIndex((c) => c.id === args.id); if (i >= 0) core.splice(i, 1); return r(null); }
    case "search_memory": {
      const q = String(args.query).toLowerCase();
      const hit = (t: string, id: string) => ({ id, text: t, payload: null, score: 0.03 + Math.random() * 0.02 });
      return r({
        facts: facts.filter((f) => `${f.subject} ${f.predicate} ${f.object}`.toLowerCase().includes(q)).map((f) => hit(`${f.subject} ${f.predicate} ${f.object}`, f.id)),
        core: core.filter((c) => c.content.toLowerCase().includes(q)).map((c) => hit(c.content, c.id)),
      });
    }
    case "memory_cortex": return r({ cells: [...facts.map((f) => ({ id: f.id, layer: "warm", label: `${f.subject} ${f.predicate} ${f.object}`, heat: f.confidence })), ...core.map((c) => ({ id: c.id, layer: "cold", label: c.content, heat: c.importance }))], max_heat: 1 });
    case "consolidate_now": return r({ episodes_seen: 4, facts_created: 1, facts_merged: 0, promoted_to_core: 0 });
    case "sessions_list": return r(sessions);
    case "session_upsert": { const s = sessions.find((x) => x.id === args.id); if (s) s.label = args.label; else sessions.push({ id: args.id, label: args.label, started_at: now() }); return r(null); }
    case "session_delete": { const i = sessions.findIndex((x) => x.id === args.id); if (i >= 0) sessions.splice(i, 1); return r(null); }
    case "skills_installed": return r(installedSkills);
    case "skills_active": return r(activeSkills.filter((a) => a.session_id === args.session));
    case "skills_search": return r(registry.filter((s) => !args.query || s.id.includes(args.query) || s.tags?.some((t) => t.includes(args.query))));
    case "skills_sync": await delay(400); return r(null);
    case "skills_install": { const e = registry.find((s) => s.id === args.id); if (e && !installedSkills.some((s) => s.id === e.id)) installedSkills.push({ ...e, trust: "community" }); return r("/home/daniel/.mnemos/skills/" + args.id); }
    case "skills_uninstall": { const i = installedSkills.findIndex((s) => s.id === args.id); if (i >= 0) installedSkills.splice(i, 1); return r(null); }
    case "skills_activate": activeSkills.push({ session_id: args.session, skill_id: args.id, activated_at: now() }); return r(null);
    case "skills_deactivate": activeSkills = activeSkills.filter((a) => !(a.session_id === args.session && a.skill_id === args.id)); return r(null);
    case "get_config": return r(config);
    case "save_config": config = args.config; await delay(600); return r(null);
    case "read_raw_config": return r("identity: Mnemos\nmnemos:\n  data_dir: /home/daniel/.mnemos/mnemos\n");
    case "write_raw_config": return r(null);
    case "brain_graph_data": return r({ notes, edges });
    case "brain_list_tasks": return r(args.status ? tasks.filter((t) => t.status === args.status) : tasks);
    case "brain_create_task": { const t = { id: `t${Date.now()}`, title: args.title, status: "pending", priority: args.priority ?? 1, created_at: now() }; tasks.push(t); return r(t); }
    case "brain_update_task": { const t = tasks.find((x) => x.id === args.id); if (t) Object.assign(t, Object.fromEntries(Object.entries(args).filter(([k, v]) => k !== "id" && v != null))); return r(t); }
    case "brain_delete_task": tasks = tasks.filter((t) => t.id !== args.id); return r(null);
    case "brain_create_note": { const n = { id: `n${Date.now()}`, title: args.title, content: args.content ?? "", tags: args.tags ?? [], created_at: now() }; notes.push(n); return r(n); }
    case "brain_update_note": { const n = notes.find((x) => x.id === args.id); if (n) Object.assign(n, Object.fromEntries(Object.entries(args).filter(([k, v]) => k !== "id" && v != null))); return r(n); }
    case "brain_delete_note": { const i = notes.findIndex((n) => n.id === args.id); if (i >= 0) notes.splice(i, 1); return r(null); }
    case "brain_connect_notes": { const e = { id: `g${Date.now()}`, from_id: args.from ?? args.fromId, to_id: args.to ?? args.toId, relation: args.relation ?? "related" }; edges.push(e); return r(e); }
    case "brain_delete_edge": { const i = edges.findIndex((e) => e.id === args.id); if (i >= 0) edges.splice(i, 1); return r(null); }
    case "run_decay": return r({ decayed: 3, flagged_for_review: 1, deleted: 0, dry_run: args.dryRun });
    case "run_reindex": return r({ facts_reindexed: facts.length, core_reindexed: core.length, errors: 0 });
    case "run_backup": return r("/home/daniel/.mnemos/backups/mnemos-2026-09-03.db");
    case "run_restore": return r("restaurado");
    case "run_compact": return r(null);
    case "generate_encryption_key": return r("f0e1d2c3b4a5968778695a4b3c2d1e0ff0e1d2c3b4a5968778695a4b3c2d1e0f");
    case "sync_status": return r("sync repo: /home/daniel/.mnemos/sync (clean)");
    case "sync_init": case "sync_push": case "sync_pull": return r("ok");
    case "http_status": return r(http);
    case "http_start": http = { ...http, running: true, port: args.port ?? http.port, api_key: args.apiKey ?? http.api_key, url: `http://127.0.0.1:${args.port ?? http.port}` }; return r(http);
    case "http_stop": http = { ...http, running: false, url: null }; return r(http);
    case "http_save_settings": http = { ...http, port: args.port, api_key: args.apiKey, autostart: args.autostart }; return r(null);
    case "mcp_clients_status": return r({ binary: "/home/daniel/.local/bin/mnemos", clients });
    case "mcp_client_install": { const c = clients.find((x) => x.id === args.client)!; c.installed = true; c.installed_as = args.url ? "remote" : "local"; return r(c.config_path); }
    case "mcp_client_uninstall": { const c = clients.find((x) => x.id === args.client)!; c.installed = false; c.installed_as = null; return r(true); }
    case "mcp_client_snippet": {
      const c = clients.find((x) => x.id === args.client);
      const entry = args.url
        ? { url: args.url, ...(args.apiKey ? { headers: { Authorization: `Bearer ${args.apiKey}` } } : {}) }
        : { command: args.binary, args: ["mcp", "serve"] };
      if (c?.id === "codex") return r(args.url ? `[mcp_servers.mnemos]\nurl = "${args.url}"\n` : `[mcp_servers.mnemos]\ncommand = "${args.binary}"\nargs = ["mcp", "serve"]\n`);
      return r(JSON.stringify({ mcpServers: { mnemos: entry } }, null, 2) + "\n");
    }
    case "chat_stream": {
      const topic = `mnemos://chat/${args.requestId}`;
      (async () => {
        await delay(300);
        emit(topic, { kind: "tool_start", server: "mnemos", tool: "memory_recall", input: { q: args.message } });
        await delay(500);
        emit(topic, { kind: "tool_end", server: "mnemos", tool: "memory_recall", is_error: false, output_preview: "3 memorias · 41 ms" });
        const reply = `Recordado: **${args.message}**\n\nLo guardo en la sesión \`${args.session}\`. Cuando consolide, pasará a ser un hecho.`;
        for (const word of reply.split(/(?<=\s)/)) {
          await delay(40);
          emit(topic, { kind: "text", text: word });
        }
        emit(topic, { kind: "done" });
        episodes.push({ id: `e${Date.now()}`, session_id: args.session, role: "user", content: args.message, created_at: now() });
        episodes.push({ id: `e${Date.now() + 1}`, session_id: args.session, role: "assistant", content: reply, created_at: now() });
      })();
      await delay(2500);
      return r(null);
    }
    default:
      throw new Error(`mock: comando sin implementar: ${cmd}`);
  }
}
