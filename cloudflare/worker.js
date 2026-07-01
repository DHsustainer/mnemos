/**
 * Mnemos install worker — mnemos.danielherrera.pro
 *
 * Routes:
 *   GET /install          → sirve install.sh (mnemos)
 *   GET /                 → página de presentación
 *   *                     → 404
 */

const INSTALL_SCRIPT_URL =
  "https://raw.githubusercontent.com/DHsustainer/mnemos/main/scripts/install.sh";

const HOME_HTML = `<!DOCTYPE html>
<html lang="es">
<head>
  <meta charset="UTF-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1.0" />
  <title>Daniel Herrera · dhsustainer</title>
  <style>
    :root { --fg: #e2e8f0; --bg: #0f172a; --accent: #7c3aed; --dim: #64748b; }
    * { box-sizing: border-box; margin: 0; padding: 0; }
    body { font-family: 'SF Mono', 'Fira Code', monospace; background: var(--bg); color: var(--fg);
           min-height: 100vh; display: flex; align-items: center; justify-content: center; padding: 2rem; }
    .card { max-width: 640px; width: 100%; }
    h1 { font-size: 1.5rem; color: var(--accent); margin-bottom: 0.5rem; }
    p  { color: var(--dim); margin-bottom: 1.5rem; line-height: 1.6; }
    .cmd { background: #1e293b; border: 1px solid #334155; border-radius: 6px;
           padding: 1rem 1.25rem; font-size: 0.9rem; color: #a5f3fc;
           white-space: pre; overflow-x: auto; margin-bottom: 2rem; }
    a { color: var(--accent); text-decoration: none; }
    a:hover { text-decoration: underline; }
    .links { color: var(--dim); font-size: 0.85rem; }
    .links a { color: #94a3b8; }
  </style>
</head>
<body>
  <div class="card">
    <h1>Mnemos</h1>
    <p>Motor de memoria persistente para agentes de IA.<br>Un binario · SQLite · MCP · local-first.</p>
    <div class="cmd">curl -fsSL https://mnemos.danielherrera.pro/install | bash</div>
    <p class="links">
      <a href="https://github.com/DHsustainer/mnemos">GitHub</a> ·
      <a href="https://github.com/DHsustainer/mnemos/releases/latest">Releases</a> ·
      <a href="https://github.com/DHsustainer/mnemos/blob/main/README.md">Docs</a>
    </p>
  </div>
</body>
</html>`;

export default {
  async fetch(request) {
    const { pathname } = new URL(request.url);

    // GET /install  o  /install.sh
    if (pathname === "/install" || pathname === "/install.sh") {
      const upstream = await fetch(INSTALL_SCRIPT_URL, {
        headers: { "User-Agent": "mnemos-install-worker/1.0" },
      });

      if (!upstream.ok) {
        return new Response(
          `# Error: no se pudo obtener el script (${upstream.status})\n` +
            `# Descárgalo directamente: ${INSTALL_SCRIPT_URL}\n`,
          {
            status: 502,
            headers: { "Content-Type": "text/plain; charset=utf-8" },
          }
        );
      }

      const script = await upstream.text();
      return new Response(script, {
        status: 200,
        headers: {
          "Content-Type": "text/plain; charset=utf-8",
          "Cache-Control": "public, max-age=300", // 5 min cache
          "X-Content-Type-Options": "nosniff",
        },
      });
    }

    // GET /
    if (pathname === "/" || pathname === "") {
      return new Response(HOME_HTML, {
        status: 200,
        headers: { "Content-Type": "text/html; charset=utf-8" },
      });
    }

    // 404
    return new Response("Not found", { status: 404 });
  },
};
