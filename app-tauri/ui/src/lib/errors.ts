/**
 * Traduce los errores más comunes que llegan crudos desde el backend de Rust.
 *
 * No es una capa de traducción completa —enumerar cada posible error de Rust no es
 * realista, y muchos mensajes del motor ya vienen en español y explican qué hacer
 * (ver `crates/mnemos/src/error.rs`, `crates/mnemos-core/src/health.rs`)—. Esto
 * cubre los casos que sí eran opacos de verdad: el genérico "app not booted" que
 * `require()` devuelve en cada comando de Tauri cuando el arranque aún no terminó,
 * y el ruido de `Error: ` que antepone `String(e)` sobre cualquier error de
 * invoke(). Todo lo demás pasa tal cual: un mensaje que ya es legible no necesita
 * que se le invente una traducción.
 */
export function friendlyError(e: unknown): string {
  let msg = e instanceof Error ? e.message : String(e);
  msg = msg.replace(/^Error:\s*/i, "").trim();

  if (msg.includes("app not booted")) {
    return "Mnemos todavía está arrancando — espera un momento y vuelve a intentarlo.";
  }
  if (/^error sending request|error trying to connect|connection refused/i.test(msg)) {
    return `No se pudo conectar: ${msg}`;
  }

  return msg;
}
