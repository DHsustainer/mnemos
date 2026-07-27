import { AlertTriangle, type LucideIcon } from "lucide-react";
import type * as React from "react";
import { cn } from "../../lib/utils";

/*
  Estados de carga, vacío y error. Uno solo de cada, como en Hermes: antes cada
  panel centraba su propio "Cargando…" con un gris distinto.
*/

/** Indicador de carga. Nunca se escribe el texto "Cargando…" a pelo. */
export function Loader({
  label,
  className,
}: {
  label?: string;
  className?: string;
}) {
  return (
    <div
      role="status"
      aria-live="polite"
      className={cn(
        "flex items-center justify-center gap-2 text-sm text-text-dim",
        className
      )}
    >
      {/* Tres puntos que laten desfasados: legible a cualquier tamaño y sin
          depender de un spinner que gira contra el grano del resto de la UI. */}
      <span className="flex gap-1">
        {[0, 1, 2].map((i) => (
          <span
            key={i}
            className="size-1.5 animate-pulse rounded-full bg-text-dim"
            style={{ animationDelay: `${i * 140}ms` }}
          />
        ))}
      </span>
      {label && <span>{label}</span>}
    </div>
  );
}

export function LoaderPanel({ label }: { label?: string }) {
  return (
    <div className="flex h-full flex-1 items-center justify-center">
      <Loader label={label} />
    </div>
  );
}

/** Estado vacío: icono discreto, una frase, y como mucho una acción. */
export function EmptyState({
  icon: Icon,
  title,
  description,
  action,
  className,
}: {
  icon?: LucideIcon;
  title: string;
  description?: string;
  action?: React.ReactNode;
  className?: string;
}) {
  return (
    <div
      className={cn(
        "flex flex-1 flex-col items-center justify-center gap-3 px-8 text-center",
        className
      )}
    >
      {Icon && (
        <div className="flex size-11 items-center justify-center rounded-full bg-surface-2">
          <Icon size={20} className="text-text-dim" />
        </div>
      )}
      <div className="space-y-1">
        <p className="text-sm font-medium text-text">{title}</p>
        {description && (
          <p className="max-w-sm text-xs leading-relaxed text-text-dim">
            {description}
          </p>
        )}
      </div>
      {action}
    </div>
  );
}

/** Error. Sin chip de fondo ni caja: icono, título y detalle. */
export function ErrorState({
  title,
  detail,
  action,
  className,
}: {
  title: string;
  detail?: string;
  action?: React.ReactNode;
  className?: string;
}) {
  return (
    <div className={cn("flex items-start gap-2.5", className)}>
      <AlertTriangle size={15} className="mt-0.5 shrink-0 text-danger" />
      <div className="min-w-0 space-y-1">
        <p className="text-sm font-medium text-danger">{title}</p>
        {detail && (
          <p className="break-words text-xs leading-relaxed text-text-muted">
            {detail}
          </p>
        )}
        {action}
      </div>
    </div>
  );
}
