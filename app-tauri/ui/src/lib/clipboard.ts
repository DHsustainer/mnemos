import { useCallback, useEffect, useState } from "react";

/**
 * Copiar al portapapeles con confirmación visual breve.
 *
 * Tres pantallas hacían `navigator.clipboard.writeText(...)` a pelo, cada una con
 * su propio "copiado" o sin ninguno. Esto lo unifica: `copy(texto)` y `copied`
 * queda a `true` durante un momento, para que el botón pueda decir que lo hizo.
 */
export function useCopy(resetMs = 1600) {
  const [copied, setCopied] = useState(false);

  useEffect(() => {
    if (!copied) return;
    const t = setTimeout(() => setCopied(false), resetMs);
    return () => clearTimeout(t);
  }, [copied, resetMs]);

  const copy = useCallback(async (text: string) => {
    try {
      await navigator.clipboard.writeText(text);
      setCopied(true);
    } catch {
      // Sin portapapeles (webview sin permiso, tests): el texto sigue visible en
      // pantalla y seleccionable — no hay nada más que hacer aquí.
      setCopied(false);
    }
  }, []);

  return { copied, copy };
}
