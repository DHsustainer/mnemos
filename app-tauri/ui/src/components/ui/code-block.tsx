import { Check, Copy } from "lucide-react";
import { cn } from "@/lib/utils";
import { useCopy } from "@/lib/clipboard";
import { Button } from "./button";

/**
 * Bloque de texto para copiar: un snippet de config, una URL, una clave.
 *
 * Monoespaciado sobre `bg`, con el botón de copiar dentro del propio bloque —
 * el texto y la acción sobre el texto van juntos, no en una barra aparte.
 */
export function CodeBlock({
  code,
  label,
  className,
  compact,
}: {
  code: string;
  /** Rótulo pequeño encima (p. ej. la ruta del fichero donde va). */
  label?: string;
  className?: string;
  /** Una sola línea: sin scroll vertical, todo en una fila. */
  compact?: boolean;
}) {
  const { copied, copy } = useCopy();
  return (
    <div className={cn("space-y-1", className)}>
      {label && (
        <div className="truncate font-mono text-[11px] text-text-dim" title={label}>
          {label}
        </div>
      )}
      <div className="group relative rounded-md border border-border bg-bg">
        <pre
          className={cn(
            "overflow-x-auto whitespace-pre font-mono text-xs leading-relaxed text-text",
            compact ? "px-3 py-2 pr-10" : "max-h-72 overflow-y-auto p-3 pr-10"
          )}
        >
          {code}
        </pre>
        <Button
          variant="ghost"
          size="icon-xs"
          className="absolute right-1.5 top-1.5"
          onClick={() => copy(code)}
          title={copied ? "Copiado" : "Copiar"}
          aria-label={copied ? "Copiado" : "Copiar"}
        >
          {copied ? <Check className="text-success" /> : <Copy />}
        </Button>
      </div>
    </div>
  );
}
