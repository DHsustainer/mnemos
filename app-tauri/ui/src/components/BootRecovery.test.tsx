import { describe, expect, it, vi, beforeEach } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { diagnose } from "./BootRecovery";

const invokeMock = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke: invokeMock }));

import BootRecovery from "./BootRecovery";

describe("diagnose", () => {
  it("reconoce una clave de cifrado equivocada", () => {
    const d = diagnose("la clave MNEMOS_KEY no corresponde a la que selló esta base");
    expect(d.title).toMatch(/clave de cifrado/i);
    expect(d.hint).toMatch(/MNEMOS_KEY/);
  });

  it("reconoce una base cifrada sin clave", () => {
    const d = diagnose("esta base está cifrada y no se ha dado ninguna clave");
    expect(d.title).toMatch(/falta la clave/i);
  });

  it("reconoce un fichero de config inexistente", () => {
    const d = diagnose("no existe el fichero de configuración: /tmp/x.yaml");
    expect(d.title).toMatch(/no existe/i);
  });

  it("reconoce un error de YAML mal formado", () => {
    const d = diagnose("invalid type: yaml: mapping values are not allowed here");
    expect(d.title).toMatch(/formato/i);
  });

  it("cae en el mensaje genérico para errores no reconocidos", () => {
    const d = diagnose("algo totalmente inesperado");
    expect(d.title).toBe("Mnemos no pudo arrancar");
    expect(d.body).toBe("algo totalmente inesperado");
    expect(d.hint).toBeUndefined();
  });
});

describe("<BootRecovery />", () => {
  beforeEach(() => {
    invokeMock.mockReset();
  });

  it("muestra el diagnóstico y permite reintentar", async () => {
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "config_path") return Promise.resolve("/home/user/.mnemos/config.yaml");
      return Promise.reject(new Error("no debería llamarse"));
    });
    const onRetry = vi.fn();
    render(<BootRecovery error="algo totalmente inesperado" onRetry={onRetry} />);

    expect(screen.getByText("Mnemos no pudo arrancar")).toBeInTheDocument();
    await waitFor(() =>
      expect(screen.getByText("/home/user/.mnemos/config.yaml")).toBeInTheDocument()
    );

    await userEvent.click(screen.getByRole("button", { name: /reintentar/i }));
    expect(onRetry).toHaveBeenCalledTimes(1);
  });

  it("carga el config crudo al abrir el editor y guarda con write_raw_config", async () => {
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "config_path") return Promise.resolve("/x/config.yaml");
      if (cmd === "read_raw_config") return Promise.resolve("identity: yo\n");
      if (cmd === "write_raw_config") return Promise.resolve();
      return Promise.reject(new Error(`comando inesperado: ${cmd}`));
    });
    const onRetry = vi.fn();
    render(<BootRecovery error="esta base está cifrada y no se ha dado ninguna clave" onRetry={onRetry} />);

    await userEvent.click(screen.getByRole("button", { name: /editar el config aquí/i }));
    const textarea = await screen.findByRole<HTMLTextAreaElement>("textbox");
    await waitFor(() => expect(textarea).toHaveValue("identity: yo\n"));

    await userEvent.click(screen.getByRole("button", { name: /guardar y reintentar/i }));

    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("write_raw_config", { yaml: "identity: yo\n" })
    );
    expect(onRetry).toHaveBeenCalledTimes(1);
  });
});
