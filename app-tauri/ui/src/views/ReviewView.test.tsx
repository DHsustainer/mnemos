import { describe, expect, it, vi, beforeEach } from "vitest";
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

const apiMock = vi.hoisted(() => ({
  review: vi.fn(),
  suggestions: vi.fn(),
  confirmFact: vi.fn(),
  forgetFact: vi.fn(),
  supersede: vi.fn(),
}));
vi.mock("@/lib/api", async (orig) => ({ ...(await orig<typeof import("@/lib/api")>()), api: apiMock }));

import ReviewView from "./ReviewView";

const fact = (id: string, subject: string, predicate: string, object: string, confidence: number) => ({
  id, subject, predicate, object, confidence, source_agent: "consolidator", updated_at: "2026-10-01T00:00:00Z",
});

describe("ReviewView", () => {
  beforeEach(() => {
    Object.values(apiMock).forEach((m) => m.mockReset());
    apiMock.review.mockResolvedValue([
      fact("a", "Next.js", "versión", "15", 0.2),
      fact("b", "k3s", "no corren en", "servicios de Acme", 0.9),
    ]);
    apiMock.suggestions.mockResolvedValue([
      { old_id: "b", by: { id: "n1", subject: "Aurora prod", predicate: "corre en", object: "k3s" } },
    ]);
    apiMock.supersede.mockResolvedValue(undefined);
  });

  it("enseña qué contradice a un hecho y lo cierra a la historia, sin borrarlo", async () => {
    render(<ReviewView onOpenInGraph={() => {}} />);
    expect(await screen.findByText(/Lo contradice: Aurora prod corre en k3s/)).toBeInTheDocument();
    // Lo contradicho va primero, aunque su confianza sea alta.
    expect(screen.getAllByRole("listitem")[0]).toHaveTextContent("k3s");
    await userEvent.click(screen.getByRole("button", { name: /Ya no es verdad/ }));
    expect(apiMock.supersede).toHaveBeenCalledWith("b", "n1");
    expect(apiMock.forgetFact).not.toHaveBeenCalled();
    // Lo que nadie contradice se sigue pudiendo olvidar.
    expect(screen.getByRole("button", { name: /Olvidar/ })).toBeInTheDocument();
  });
});
