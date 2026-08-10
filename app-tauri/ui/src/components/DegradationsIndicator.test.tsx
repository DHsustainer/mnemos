import { describe, expect, it, vi, beforeEach } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

const invokeMock = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke: invokeMock }));

import DegradationsIndicator from "./DegradationsIndicator";

describe("<DegradationsIndicator />", () => {
  beforeEach(() => {
    invokeMock.mockReset();
  });

  it("no renderiza nada mientras la app no ha arrancado", () => {
    const { container } = render(<DegradationsIndicator booted={false} />);
    expect(invokeMock).not.toHaveBeenCalled();
    expect(container).toBeEmptyDOMElement();
  });

  it("no renderiza nada si no hay degradaciones", async () => {
    invokeMock.mockResolvedValue([]);
    const { container } = render(<DegradationsIndicator booted={true} />);
    await waitFor(() => expect(invokeMock).toHaveBeenCalledWith("degradations"));
    expect(container).toBeEmptyDOMElement();
  });

  it("muestra el contador y el detalle al hacer click", async () => {
    invokeMock.mockResolvedValue([
      { id: "no-embedder", severity: "risk", what: "sin búsqueda semántica", why: "falta fastembed", fix: "reinstala con soporte semántico" },
      { id: "stale-vectors", severity: "degraded", what: "vectores desactualizados", why: "reindex pendiente", fix: "ejecuta reindex" },
    ]);
    render(<DegradationsIndicator booted={true} />);

    const button = await screen.findByTitle("Qué no está funcionando al 100%");
    expect(button).toHaveTextContent("2");

    await userEvent.click(button);
    expect(screen.getByText("sin búsqueda semántica")).toBeInTheDocument();
    expect(screen.getByText("reinstala con soporte semántico")).toBeInTheDocument();
  });
});
