import { cn } from "../../lib/utils";

/*
  Control de elección para conjuntos pequeños y excluyentes: capas de memoria,
  vista grafo/tareas, estado de tarea. Sustituye a las filas de píldoras que
  cada pantalla se montaba a mano.

  El indicador es un fondo que se desliza, no un borde que aparece: así el
  cambio de opción se lee como movimiento y no como parpadeo.
*/
export interface SegmentedOption<T extends string> {
  readonly value: T;
  readonly label: string;
  /** Color del punto — se usa para las capas de memoria (hot/warm/cold). */
  readonly dot?: string;
  readonly title?: string;
}

export function SegmentedControl<T extends string>({
  value,
  options,
  onChange,
  className,
  size = "default",
}: {
  value: T;
  options: readonly SegmentedOption<T>[];
  onChange: (v: T) => void;
  className?: string;
  size?: "default" | "sm";
}) {
  const index = Math.max(
    0,
    options.findIndex((o) => o.value === value)
  );

  return (
    <div
      role="tablist"
      className={cn(
        "relative inline-flex items-center rounded-lg border border-border bg-bg p-0.5",
        className
      )}
    >
      {/* El indicador se posiciona por porcentaje sobre el número de opciones,
          así que no hace falta medir nada en el DOM. */}
      <span
        aria-hidden
        className="absolute inset-y-0.5 left-0.5 rounded-md bg-surface-2 transition-transform duration-150 ease-out"
        style={{
          width: `calc((100% - 0.25rem) / ${options.length})`,
          transform: `translateX(${index * 100}%)`,
        }}
      />
      {options.map((o) => {
        const active = o.value === value;
        return (
          <button
            key={o.value}
            role="tab"
            aria-selected={active}
            title={o.title}
            onClick={() => onChange(o.value)}
            className={cn(
              "relative z-10 flex flex-1 cursor-pointer items-center justify-center gap-1.5 whitespace-nowrap rounded-md font-medium transition-colors",
              size === "sm"
                ? "px-2.5 py-1 text-[11px]"
                : "px-3 py-1.5 text-xs",
              active ? "text-text" : "text-text-dim hover:text-text-muted"
            )}
          >
            {o.dot && (
              <span
                className="size-1.5 rounded-full transition-opacity"
                style={{ background: o.dot, opacity: active ? 1 : 0.55 }}
              />
            )}
            {o.label}
          </button>
        );
      })}
    </div>
  );
}
