import * as React from "react"
import { Slot } from "@radix-ui/react-slot"
import { cva, type VariantProps } from "class-variance-authority"

import { cn } from "@/lib/utils"

/*
  Botón de shadcn con la escala de Mnemos. Se edita el fichero en vez de
  envolverlo: con shadcn el componente es código propio, y envolverlo dejaría
  dos fuentes de verdad para el mismo control.

  Qué cambia respecto al generado:
  - Densidad de app de escritorio (Hermes), no de web: alturas más bajas y
    texto de 12px por defecto. Con `h-9 text-sm` la barra de herramientas del
    grafo no cabía junto a la búsqueda.
  - Sin `shadow` en los rellenos sólidos: el sistema es plano y la elevación se
    reserva para lo que flota de verdad (diálogos, menús).
  - Variantes `text`/`textStrong` y tamaños `icon-sm`/`icon-xs`, que shadcn no
    trae y esta UI usa en filas y barras.
*/
const buttonVariants = cva(
  "inline-flex shrink-0 cursor-pointer items-center justify-center gap-1.5 whitespace-nowrap rounded-md text-xs font-medium transition-colors focus-visible:outline-none disabled:pointer-events-none disabled:cursor-default disabled:opacity-45 [&_svg]:pointer-events-none [&_svg]:size-3.5 [&_svg]:shrink-0",
  {
    variants: {
      variant: {
        default: "bg-primary text-primary-foreground hover:bg-primary/90",
        destructive:
          "bg-destructive text-destructive-foreground hover:bg-destructive/90",
        outline:
          "border border-input bg-transparent hover:bg-accent hover:text-accent-foreground",
        secondary:
          "bg-secondary text-secondary-foreground hover:bg-surface-3",
        ghost: "text-text-muted hover:bg-accent hover:text-accent-foreground",
        link: "text-cold underline-offset-4 hover:underline",
        // Acción textual sin caja: "Cancelar", "Quitar".
        text: "text-text-muted underline-offset-4 hover:text-text hover:underline",
        // Afordancia textual enfática dentro de una fila: "Cambiar", "Ver logs".
        textStrong:
          "font-semibold text-text-muted underline underline-offset-4 hover:text-text",
      },
      size: {
        default: "px-3 py-1.5 has-[>svg]:px-2.5",
        xs: "gap-1 px-2 py-0.5 text-[0.6875rem] has-[>svg]:px-1.5 [&_svg]:size-3",
        sm: "px-2.5 py-1 has-[>svg]:px-2",
        lg: "px-5 py-2 text-sm has-[>svg]:px-4",
        // A ras, sin caja: para botones que viven dentro de una frase.
        inline: "h-auto gap-1 p-0 has-[>svg]:px-0",
        icon: "size-8",
        "icon-sm": "size-7",
        "icon-xs": "size-6 [&_svg]:size-3",
      },
    },
    defaultVariants: {
      variant: "default",
      size: "default",
    },
  }
)

export interface ButtonProps
  extends React.ButtonHTMLAttributes<HTMLButtonElement>,
    VariantProps<typeof buttonVariants> {
  asChild?: boolean
}

const Button = React.forwardRef<HTMLButtonElement, ButtonProps>(
  ({ className, variant, size, asChild = false, ...props }, ref) => {
    const Comp = asChild ? Slot : "button"
    return (
      <Comp
        className={cn(buttonVariants({ variant, size, className }))}
        ref={ref}
        {...props}
      />
    )
  }
)
Button.displayName = "Button"

export { Button, buttonVariants }
