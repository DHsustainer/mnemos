/*
  Los colores se declaran con `<alpha-value>` para que las utilidades de
  opacidad de Tailwind (`bg-surface/60`, `text-cold/70`) funcionen sobre los
  tokens. Sin eso hay que caer a valores arbitrarios con hex, que es justo
  como la UI se había desalineado.
*/
import tailwindcssAnimate from "tailwindcss-animate";

const token = (name) => `hsl(var(--${name}) / <alpha-value>)`;

export default {
  content: ["./index.html", "./src/**/*.{ts,tsx}"],
  theme: {
    extend: {
      colors: {
        // Superficies
        bg: token("bg"),
        surface: token("surface"),
        "surface-2": token("surface-2"),
        "surface-3": token("surface-3"),
        border: token("border"),
        "border-strong": token("border-strong"),

        // Texto
        text: token("text"),
        "text-muted": token("text-muted"),
        "text-dim": token("text-dim"),

        // Capas de memoria
        hot: token("hot"),
        warm: token("warm"),
        cold: token("cold"),

        // Roles
        success: token("success"),
        warning: token("warning"),
        danger: token("danger"),

        /*
          Contrato de shadcn/ui. Son los mismos colores que los de arriba: en
          `index.css` estos tokens son alias de los de Mnemos, así que ambos
          juegos de utilidades pintan lo mismo. Los componentes generados por
          el CLI se pegan sin editar; el código de la app sigue usando los
          nombres con significado (`hot`/`warm`/`cold`, `surface-*`).
        */
        background: token("background"),
        foreground: token("foreground"),
        card: {
          DEFAULT: token("card"),
          foreground: token("card-foreground"),
        },
        popover: {
          DEFAULT: token("popover"),
          foreground: token("popover-foreground"),
        },
        primary: {
          DEFAULT: token("primary"),
          foreground: token("primary-foreground"),
        },
        secondary: {
          DEFAULT: token("secondary"),
          foreground: token("secondary-foreground"),
        },
        muted: {
          DEFAULT: token("muted"),
          foreground: token("muted-foreground"),
        },
        accent: {
          DEFAULT: token("accent"),
          foreground: token("accent-foreground"),
        },
        destructive: {
          DEFAULT: token("destructive"),
          foreground: token("destructive-foreground"),
        },
        input: token("input"),
        ring: token("ring"),
      },
      borderRadius: {
        lg: "var(--radius)",
        md: "calc(var(--radius) - 2px)",
        sm: "calc(var(--radius) - 4px)",
      },
      fontFamily: {
        sans: ["Inter", "system-ui", "sans-serif"],
        mono: ["JetBrains Mono", "monospace"],
      },
      boxShadow: {
        // Sombra de elevación única para modales y paneles flotantes.
        float: "0 16px 48px -12px rgb(0 0 0 / 0.6)",
      },
    },
  },
  // Los componentes de shadcn animan por `data-[state=…]:animate-in`, que lo
  // aporta este plugin. Sin él los diálogos y menús aparecen de golpe.
  plugins: [tailwindcssAnimate],
};
