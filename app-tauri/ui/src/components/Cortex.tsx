/**
 * Córtex: todas las memorias a la vez, como tejido vivo.
 *
 * Cada celda es una memoria. El **color** dice en qué capa vive (Warm / Cold), el
 * **brillo** cuánto se usa de verdad —el calor LFRU de `crates/mnemos/src/tier.rs`— y un
 * **destello blanco** marca lo que el último recall acaba de inyectar en contexto.
 *
 * La idea es de la página Brain de colibrì, que pinta 19.456 expertos de un MoE con
 * exactamente esa gramática: color = tier de almacenamiento, brillo = calor de enrutado,
 * flash = usado en este token. Aquí el tiering de Mnemos deja de ser una nota de diseño y
 * se ve: qué recuerda el sistema, qué usa, y qué acaba de mirar.
 *
 * Solo Warm y Cold. Los episodios Hot caducan y sus ids rotan, así que pintarlos sería
 * ruido con forma de dato.
 */
import { useEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { friendlyError } from "@/lib/errors";

export type CortexCell = {
  id: string;
  layer: "warm" | "cold";
  label: string;
  heat: number;
};

type CortexData = { cells: CortexCell[]; max_heat: number };

/** Lee un token HSL del tema (`--warm: 260 79% 71%`) como `hsl(...)` con alfa. */
function token(name: string, alpha = 1): string {
  const raw = getComputedStyle(document.documentElement)
    .getPropertyValue(`--${name}`)
    .trim();
  return raw ? `hsl(${raw} / ${alpha})` : `hsla(0 0% 50% / ${alpha})`;
}

/** Cuánto dura el destello de un recall, en ms. */
const FLASH_MS = 1400;
/** Lado de la celda y separación, en px de pantalla. */
const CELL = 11;
const GAP = 3;

/**
 * Brillo por calor. La raíz cuadrada en vez de una recta porque el calor es una
 * distribución de cola larga: con escala lineal, una sola memoria muy usada aplasta a
 * todas las demás contra el suelo y el panel se ve apagado y sin información.
 */
function alphaFor(heat: number, max: number): number {
  if (heat <= 0) return 0.18;
  const t = Math.sqrt(heat / Math.max(max, 1));
  return 0.3 + 0.7 * t;
}

export default function Cortex({ flashIds }: { flashIds: string[] }) {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const wrapRef = useRef<HTMLDivElement>(null);
  const [data, setData] = useState<CortexData>({ cells: [], max_heat: 0 });
  const [hover, setHover] = useState<{ cell: CortexCell; x: number; y: number } | null>(null);
  const [error, setError] = useState<string | null>(null);

  // El destello se guarda en una ref, no en estado: se consulta en cada frame de la
  // animación y meterlo en el ciclo de render de React recrearía el bucle en cada tick.
  const flashRef = useRef<{ ids: Set<string>; at: number }>({ ids: new Set(), at: 0 });

  async function load() {
    try {
      setData(await invoke<CortexData>("memory_cortex"));
      setError(null);
    } catch (e) {
      setError(friendlyError(e));
    }
  }

  useEffect(() => {
    load();
  }, []);

  // Un recall nuevo: refrescar (el calor acaba de subir) y disparar el destello.
  useEffect(() => {
    if (!flashIds.length) return;
    flashRef.current = { ids: new Set(flashIds), at: performance.now() };
    load();
  }, [flashIds]);

  // Orden estable: primero Cold —la identidad, lo que define al usuario— y dentro de cada
  // capa por id. Sin un orden fijo, cada refresco barajaría el panel entero y el destello
  // no diría nada sobre *dónde* está lo que se acaba de usar.
  const cells = useMemo(
    () =>
      [...data.cells].sort((a, b) =>
        a.layer === b.layer ? a.id.localeCompare(b.id) : a.layer === "cold" ? -1 : 1
      ),
    [data.cells]
  );

  useEffect(() => {
    const canvas = canvasRef.current;
    const wrap = wrapRef.current;
    if (!canvas || !wrap) return;

    let raf = 0;
    const draw = () => {
      const dpr = window.devicePixelRatio || 1;
      const w = wrap.clientWidth;
      const pitch = CELL + GAP;
      const cols = Math.max(1, Math.floor(w / pitch));
      const rows = Math.ceil(cells.length / cols) || 1;
      const h = rows * pitch;

      if (canvas.width !== w * dpr || canvas.height !== h * dpr) {
        canvas.width = w * dpr;
        canvas.height = h * dpr;
        canvas.style.width = `${w}px`;
        canvas.style.height = `${h}px`;
      }
      const ctx = canvas.getContext("2d");
      if (!ctx) return;
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      ctx.clearRect(0, 0, w, h);

      const { ids, at } = flashRef.current;
      const elapsed = performance.now() - at;
      const flashing = ids.size > 0 && elapsed < FLASH_MS;
      // Decae de 1 a 0; el cuadrado hace que el fogonazo sea corto y la cola larga, que
      // es como se lee un destello sin que parezca un parpadeo.
      const flash = flashing ? Math.pow(1 - elapsed / FLASH_MS, 2) : 0;

      cells.forEach((cell, i) => {
        const x = (i % cols) * pitch;
        const y = Math.floor(i / cols) * pitch;
        const a = alphaFor(cell.heat, data.max_heat);

        ctx.fillStyle = token(cell.layer, a);
        ctx.fillRect(x, y, CELL, CELL);

        if (flash > 0 && ids.has(cell.id)) {
          ctx.fillStyle = `rgba(255,255,255,${flash})`;
          ctx.fillRect(x, y, CELL, CELL);
          // Halo: sin él, sobre un panel denso el destello se pierde entre vecinos.
          ctx.strokeStyle = `rgba(255,255,255,${flash * 0.6})`;
          ctx.lineWidth = 1;
          ctx.strokeRect(x - 1.5, y - 1.5, CELL + 3, CELL + 3);
        }
      });

      // Solo se sigue animando mientras haya destello: en reposo el canvas no consume CPU.
      if (flash > 0) raf = requestAnimationFrame(draw);
    };

    draw();
    const ro = new ResizeObserver(draw);
    ro.observe(wrap);
    // Redibuja al llegar un destello nuevo aunque el layout no cambie.
    const t = setInterval(() => {
      if (performance.now() - flashRef.current.at < FLASH_MS) draw();
    }, 200);

    return () => {
      cancelAnimationFrame(raf);
      ro.disconnect();
      clearInterval(t);
    };
  }, [cells, data.max_heat, flashIds]);

  function onMove(e: React.MouseEvent<HTMLCanvasElement>) {
    const rect = e.currentTarget.getBoundingClientRect();
    const pitch = CELL + GAP;
    const cols = Math.max(1, Math.floor(rect.width / pitch));
    const col = Math.floor((e.clientX - rect.left) / pitch);
    const row = Math.floor((e.clientY - rect.top) / pitch);
    const i = row * cols + col;
    if (col < 0 || col >= cols || i < 0 || i >= cells.length) {
      setHover(null);
      return;
    }
    setHover({ cell: cells[i], x: e.clientX - rect.left, y: e.clientY - rect.top });
  }

  const used = cells.filter((c) => c.heat > 0).length;

  return (
    <div className="p-4 space-y-3">
      <div className="flex items-center gap-4 text-xs text-text-muted flex-wrap">
        <span className="flex items-center gap-1.5">
          <span className="inline-block w-3 h-3 rounded-sm bg-warm" /> Warm (facts)
        </span>
        <span className="flex items-center gap-1.5">
          <span className="inline-block w-3 h-3 rounded-sm bg-cold" /> Cold (core)
        </span>
        <span className="text-text-dim">brillo = uso · destello = recall</span>
        <span className="ml-auto">
          <span className="text-text">{used}</span> de {cells.length} usadas alguna vez ·
          calor máx <span className="text-text">{data.max_heat}</span>
        </span>
      </div>

      {error && (
        <div role="alert" className="text-xs text-danger">
          {error}
        </div>
      )}

      {cells.length === 0 ? (
        <div className="text-sm text-text-dim py-8 text-center">
          Todavía no hay memorias Warm ni Cold que pintar.
        </div>
      ) : (
        <div ref={wrapRef} className="relative">
          <canvas
            ref={canvasRef}
            onMouseMove={onMove}
            onMouseLeave={() => setHover(null)}
            className="block"
            role="img"
            aria-label={`Mapa de calor de memoria: ${cells.length} celdas, ${used} usadas alguna vez, calor máximo ${data.max_heat}. El color indica la capa (warm o cold) y el brillo cuánto se usa cada recuerdo; pasar el ratón sobre una celda muestra su detalle.`}
          />
          {hover && (
            <div
              className="pointer-events-none absolute z-10 max-w-xs bg-surface-2 border border-border rounded-md px-2 py-1.5 text-xs shadow-lg"
              style={{
                left: Math.min(hover.x + 12, (wrapRef.current?.clientWidth ?? 0) - 260),
                top: hover.y + 12,
              }}
            >
              <div className="text-text">{hover.cell.label}</div>
              <div className="text-text-dim mt-0.5">
                {hover.cell.layer} · calor {hover.cell.heat}
              </div>
            </div>
          )}
        </div>
      )}
    </div>
  );
}
