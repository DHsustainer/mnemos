import { describe, expect, it, vi, beforeEach } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

const invokeMock = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke: invokeMock }));

import SessionsPane from "./SessionsPane";

const sessions = [
  { id: "default", label: null, started_at: "2026-09-01T10:00:00Z" },
  { id: "trabajo", label: "Cosas del curro", started_at: "2026-09-02T10:00:00Z" },
];

describe("<SessionsPane />", () => {
  beforeEach(() => {
    invokeMock.mockReset();
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "sessions_list") return sessions;
      return null;
    });
  });

  it("marca la activa y no deja borrarla", async () => {
    render(<SessionsPane disabled={false} active="default" onSelect={() => {}} />);
    await screen.findByText("trabajo");
    expect(screen.getByText("activa")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /Activa/ })).toBeDisabled();
    // La activa no ofrece "Usar"; la otra sí.
    expect(screen.getAllByRole("button", { name: "Usar" })).toHaveLength(1);
  });

  it("crear valida el id, crea y cambia a la nueva sesión", async () => {
    const onSelect = vi.fn();
    render(<SessionsPane disabled={false} active="default" onSelect={onSelect} />);
    await screen.findByText("trabajo");
    const create = screen.getByRole("button", { name: /Crear/ });
    expect(create).toBeDisabled();
    await userEvent.type(screen.getByPlaceholderText(/trabajo, diario/), "diario 2026");
    expect(create).toBeDisabled(); // espacio no permitido
    await userEvent.clear(screen.getByPlaceholderText(/trabajo, diario/));
    await userEvent.type(screen.getByPlaceholderText(/trabajo, diario/), "diario-2026");
    await userEvent.click(create);
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("session_upsert", { id: "diario-2026", label: null })
    );
    expect(onSelect).toHaveBeenCalledWith("diario-2026");
  });

  it("borrar pide confirmación en el propio botón, sin diálogo nativo", async () => {
    render(<SessionsPane disabled={false} active="default" onSelect={() => {}} />);
    await screen.findByText("trabajo");
    const del = screen.getByRole("button", { name: "Eliminar" });
    await userEvent.click(del);
    expect(invokeMock).not.toHaveBeenCalledWith("session_delete", expect.anything());
    await userEvent.click(screen.getByRole("button", { name: "¿Seguro?" }));
    await waitFor(() => expect(invokeMock).toHaveBeenCalledWith("session_delete", { id: "trabajo" }));
  });

  it("la etiqueta se edita en un diálogo propio", async () => {
    render(<SessionsPane disabled={false} active="default" onSelect={() => {}} />);
    await screen.findByText("trabajo");
    await userEvent.click(screen.getAllByRole("button", { name: /Etiqueta/ })[1]);
    const input = await screen.findByPlaceholderText("Sin etiqueta");
    expect(input).toHaveValue("Cosas del curro");
    await userEvent.clear(input);
    await userEvent.type(input, "Oficina{Enter}");
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("session_upsert", { id: "trabajo", label: "Oficina" })
    );
  });
});
