import { Search, X } from "lucide-react"

import { cn } from "@/lib/utils"

/**
 * Único campo de búsqueda de la app: sin caja, subrayado al enfocar.
 *
 * No sale de shadcn (no trae buscador) pero se compone con sus tokens. Regla
 * heredada de Hermes: las listas vacías lo esconden en vez de ofrecer un
 * buscador sobre nada.
 */
export function SearchField({
  value,
  onChange,
  placeholder,
  className,
  autoFocus,
  onEnter,
}: {
  value: string
  onChange: (v: string) => void
  placeholder?: string
  className?: string
  autoFocus?: boolean
  onEnter?: () => void
}) {
  return (
    <div className={cn("relative flex-1", className)}>
      <Search
        size={13}
        className="pointer-events-none absolute left-0 top-1/2 -translate-y-1/2 text-text-dim"
      />
      <input
        value={value}
        autoFocus={autoFocus}
        onChange={(e) => onChange(e.target.value)}
        onKeyDown={(e) => e.key === "Enter" && onEnter?.()}
        placeholder={placeholder}
        className="w-full border-0 border-b border-border bg-transparent py-1 pl-5 pr-6 text-xs text-text transition-colors placeholder-dim hover:border-border-strong focus:border-warm focus:outline-none"
      />
      {value && (
        <button
          onClick={() => onChange("")}
          aria-label="Limpiar búsqueda"
          className="absolute right-0 top-1/2 -translate-y-1/2 cursor-pointer text-text-dim transition-colors hover:text-text"
        >
          <X size={12} />
        </button>
      )}
    </div>
  )
}
