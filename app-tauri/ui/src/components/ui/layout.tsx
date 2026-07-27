import type * as React from "react";
import { cn } from "../../lib/utils";

/*
  Piezas de disposición compartidas.

  Regla del sistema de Hermes que se adopta aquí: **plano, no encajado**. No hay
  tarjeta dentro de tarjeta ni bordes divisorios dentro de un panel; se agrupa
  con espacio en blanco y, como mucho, un filete. Mnemos venía haciendo lo
  contrario en todas las pantallas.
*/

/** Padding lateral de página. Una sola fuente, en vez de px-4/px-5 a ojo. */
export const PAGE_INSET_X = "px-4";

/** Barra superior de un panel: título a la izquierda, acciones a la derecha. */
export function PaneHeader({
  title,
  subtitle,
  children,
  className,
}: {
  title?: React.ReactNode;
  subtitle?: React.ReactNode;
  children?: React.ReactNode;
  className?: string;
}) {
  return (
    <div
      className={cn(
        "flex shrink-0 flex-wrap items-center gap-3 border-b border-border py-2.5",
        PAGE_INSET_X,
        className
      )}
    >
      {(title || subtitle) && (
        <div className="min-w-0 leading-tight">
          {title && (
            <div className="truncate text-sm font-medium text-text">{title}</div>
          )}
          {subtitle && (
            <div className="truncate text-[11px] text-text-dim">{subtitle}</div>
          )}
        </div>
      )}
      {children}
    </div>
  );
}

/**
 * Sección de ajustes: cabecera a ras y contenido, sin caja alrededor.
 * Separa por espacio, no por borde.
 */
export function Section({
  title,
  description,
  children,
  className,
}: {
  title: string;
  description?: string;
  children: React.ReactNode;
  className?: string;
}) {
  return (
    <section className={cn("space-y-3", className)}>
      <div className="space-y-0.5">
        <h2 className="text-sm font-semibold text-text">{title}</h2>
        {description && (
          <p className="text-xs leading-relaxed text-text-dim">{description}</p>
        )}
      </div>
      {children}
    </section>
  );
}

/**
 * Fila de etiqueta + descripción + acción. Plana y alineada a la izquierda,
 * sin sangría por fila que pelee con las cabeceras.
 */
export function ListRow({
  label,
  description,
  action,
  className,
}: {
  label: React.ReactNode;
  description?: React.ReactNode;
  action?: React.ReactNode;
  className?: string;
}) {
  return (
    <div
      className={cn(
        "flex items-center justify-between gap-4 py-2",
        className
      )}
    >
      <div className="min-w-0 space-y-0.5">
        <div className="text-sm text-text">{label}</div>
        {description && (
          <div className="text-xs leading-relaxed text-text-dim">
            {description}
          </div>
        )}
      </div>
      {action && <div className="shrink-0">{action}</div>}
    </div>
  );
}

/**
 * Campo de formulario: etiqueta, control y pista, con un solo tamaño y color.
 * Envuelve al control en un `<label>`, así que el texto de la etiqueta enfoca
 * el campo sin tener que emparejar `htmlFor`/`id` a mano en cada llamada.
 */
export function Field({
  label,
  hint,
  children,
}: {
  label: string;
  hint?: string;
  children: React.ReactNode;
}) {
  return (
    <label className="block space-y-1.5">
      <span className="block text-xs font-medium text-text-muted">{label}</span>
      {children}
      {hint && <span className="block text-[11px] text-text-dim">{hint}</span>}
    </label>
  );
}
