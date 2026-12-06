// Mnemos para OpenCode: graba cada mensaje tuyo y cada respuesta en tu memoria local.
//
// Instalación: copia este fichero a ~/.config/opencode/plugins/ (OpenCode carga solo lo
// que hay ahí). Nunca bloquea ni rompe OpenCode: si Mnemos no está, no pasa nada.
//
// API de plugins v2 de OpenCode (2.x): `setup(ctx)` con `ctx.session.hook("prompt")`
// para el mensaje del usuario y el evento `session.text.ended` para cada bloque de texto
// terminado de la respuesta. Los eventos `*.delta` son streaming y se ignoran.
import { spawn } from "node:child_process";
import { homedir } from "node:os";

const BIN = process.env.MNEMOS_BIN || `${homedir()}/.local/bin/mnemos`;

function record(sessionID, role, text, cwd) {
  if (!sessionID || !text || !text.trim()) return;
  const args = [];
  // Para probar contra una base aislada sin tocar la de verdad.
  if (process.env.MNEMOS_RECORD_CONFIG) args.push("--config", process.env.MNEMOS_RECORD_CONFIG);
  args.push("record", "--session", sessionID, "--role", role, "--client", "opencode", "--cwd", cwd);
  try {
    const p = spawn(BIN, args, { stdio: ["pipe", "ignore", "ignore"], detached: false });
    p.on("error", () => {});
    p.stdin.on("error", () => {});
    p.stdin.end(text);
  } catch {}
}

// Los subagentes emiten los mismos eventos: solo se graba la conversación principal.
async function isChild(ctx, sessionID) {
  try {
    const s = await ctx.session.get({ sessionID });
    return Boolean(s?.parentID ?? s?.data?.parentID);
  } catch {
    return false;
  }
}

const seen = new Set();

export default {
  id: "mnemos-record",
  async setup(ctx) {
    // La carpeta del proyecto la da OpenCode: el proceso del plugin puede correr en
    // otro directorio (en `opencode run` se vio el home en vez de la carpeta real).
    const cwd = ctx.location?.directory || process.cwd();
    const prompt = await ctx.session.hook("prompt", async (p) => {
      try {
        const sessionID = p?.sessionID ?? p?.properties?.sessionID;
        const text = p?.prompt?.text ?? p?.properties?.prompt?.text;
        if (!(await isChild(ctx, sessionID))) record(sessionID, "user", text, cwd);
      } catch {}
    });
    const abort = new AbortController();
    (async () => {
      for await (const e of ctx.event.subscribe({ signal: abort.signal })) {
        if (e?.type !== "session.text.ended") continue;
        const d = e.data || {};
        const key = `${d.assistantMessageID}:${(d.text || "").length}`;
        if (seen.has(key)) continue;
        seen.add(key);
        if (!(await isChild(ctx, d.sessionID))) record(d.sessionID, "assistant", d.text, cwd);
      }
    })().catch(() => {});
    return async () => {
      abort.abort();
      try { await prompt?.dispose?.(); } catch {}
    };
  },
};
