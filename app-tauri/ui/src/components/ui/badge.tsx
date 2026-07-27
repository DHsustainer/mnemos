import * as React from "react"
import { cva, type VariantProps } from "class-variance-authority"

import { cn } from "@/lib/utils"

/*
  Badge de shadcn con las etiquetas de dominio de Mnemos añadidas.

  Las variantes `hot`/`warm`/`cold` son las tres capas de memoria y
  `success`/`warning`/`danger` los tonos de los nodos del grafo: usar el badge
  para marcar una capa deja el mismo color que ya tiene esa capa en el lienzo.

  Se quita el `shadow` y se baja el tamaño respecto al generado — aquí un badge
  acompaña a texto de 12px, no a un titular.
*/
const badgeVariants = cva(
  "inline-flex items-center gap-1 rounded px-1.5 py-0.5 text-[11px] font-medium transition-colors",
  {
    variants: {
      variant: {
        default: "bg-primary text-primary-foreground",
        secondary: "bg-secondary text-secondary-foreground",
        destructive: "bg-destructive text-destructive-foreground",
        outline: "border border-border text-foreground",
        neutral: "bg-surface-2 text-text-muted",
        hot: "bg-hot/15 text-hot",
        warm: "bg-warm/15 text-warm",
        cold: "bg-cold/15 text-cold",
        success: "bg-success/15 text-success",
        warning: "bg-warning/15 text-warning",
        danger: "bg-danger/15 text-danger",
      },
    },
    defaultVariants: {
      variant: "neutral",
    },
  }
)

export interface BadgeProps
  extends React.HTMLAttributes<HTMLDivElement>,
    VariantProps<typeof badgeVariants> {}

function Badge({ className, variant, ...props }: BadgeProps) {
  return (
    <span className={cn(badgeVariants({ variant }), className)} {...props} />
  )
}

export { Badge, badgeVariants }
