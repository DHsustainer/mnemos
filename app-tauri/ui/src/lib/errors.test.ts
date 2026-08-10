import { describe, expect, it } from "vitest";
import { friendlyError } from "./errors";

describe("friendlyError", () => {
  it("traduce 'app not booted' a un mensaje en español sin jerga", () => {
    expect(friendlyError(new Error("app not booted"))).toBe(
      "Mnemos todavía está arrancando — espera un momento y vuelve a intentarlo."
    );
  });

  it("quita el prefijo 'Error: ' que antepone invoke()", () => {
    expect(friendlyError(new Error("Error: algo salió mal"))).toBe(
      "algo salió mal"
    );
  });

  it("marca los errores de conexión con un prefijo reconocible", () => {
    expect(
      friendlyError(new Error("error sending request for url (http://x)"))
    ).toMatch(/^No se pudo conectar:/);
  });

  it("deja pasar sin cambios un mensaje que ya es legible", () => {
    expect(friendlyError(new Error("la clave no corresponde"))).toBe(
      "la clave no corresponde"
    );
  });

  it("convierte valores que no son Error a texto", () => {
    expect(friendlyError("boom")).toBe("boom");
    expect(friendlyError({ weird: true })).toBe("[object Object]");
  });
});
