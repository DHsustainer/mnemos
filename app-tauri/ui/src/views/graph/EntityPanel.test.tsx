import { describe, expect, it, vi, beforeEach } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { EntityDetail, KnowledgeGraph } from "@/lib/api";

const apiMock = vi.hoisted(() => ({
  entity: vi.fn(),
  history: vi.fn(),
  merge: vi.fn(),
  unmerge: vi.fn(),
  confirmFact: vi.fn(),
  forgetFact: vi.fn(),
}));
vi.mock("@/lib/api", async (orig) => ({ ...(await orig<typeof import("@/lib/api")>()), api: apiMock }));

import EntityPanel from "./EntityPanel";

const prov = (project: string | null) => ({
  session_id: "s1", project, project_path: null, agent: "consolidator", trust: 0.8, cited_episodes: 0,
});

const detail: EntityDetail = {
  id: "api core",
  label: "api-core",
  kind: "entity",
  aliases: ["el api"],
  names: ["API Core", "api-core"],
  projects: ["acme"],
  facts: [
    { id: "f1", direction: "out", subject: "api-core", predicate: "usa", object: "Postgres", other: "postgres", confidence: 0.9, needs_review: false, created_at: "2026-09-01T00:00:00Z", updated_at: "2026-09-02T00:00:00Z", provenance: prov("acme") },
    { id: "f2", direction: "out", subject: "api-core", predicate: "corre en", object: "Dokploy", other: null, confidence: 0.3, needs_review: true, created_at: "2026-08-01T00:00:00Z", updated_at: "2026-08-01T00:00:00Z", provenance: prov(null) },
    { id: "f3", direction: "in", subject: "PWA", predicate: "llama a", object: "api-core", other: "pwa", confidence: 0.8, needs_review: false, created_at: "2026-09-01T00:00:00Z", updated_at: "2026-09-03T00:00:00Z", provenance: prov("acme") },
  ],
};

const graph: KnowledgeGraph = {
  nodes: [
    { id: "api core", label: "api-core", kind: "entity", fact_count: 3, degree: 3, names: [], needs_review: 1, path: null },
    { id: "backend", label: "Backend", kind: "entity", fact_count: 2, degree: 1, names: [], needs_review: 0, path: null },
  ],
  edges: [],
  stats: { facts: 3, entities: 2, projects: 0, relations: 0, attributes: 0, documents: 0, hidden_nodes: 0, first_fact_at: null, last_fact_at: null },
};

function setup() {
  const props = { onNavigate: vi.fn(), onClose: vi.fn(), onChanged: vi.fn() };
  render(<EntityPanel id="api core" graph={graph} {...props} />);
  return props;
}

describe("EntityPanel", () => {
  beforeEach(() => {
    Object.values(apiMock).forEach((m) => m.mockReset());
    apiMock.entity.mockResolvedValue(detail);
    apiMock.history.mockResolvedValue([]);
  });

  it("enseña lo que dejó de ser verdad, con su intervalo y el motivo", async () => {
    apiMock.history.mockResolvedValue([
      {
        id: "h1", fact_id: "f2", subject: "api-core", predicate: "corre en", object: "Heroku",
        confidence: 0.8, source_agent: "consolidator",
        valid_from: "2026-03-01T00:00:00Z", valid_to: "2026-08-01T00:00:00Z",
        reason: "superseded", superseded_by: "f9",
      },
    ]);
    setup();
    expect(await screen.findByText("Lo que dejó de ser verdad")).toBeInTheDocument();
    expect(screen.getByText("Heroku")).toHaveClass("line-through");
    expect(screen.getByText(/otro hecho lo dejó obsoleto/)).toBeInTheDocument();
    expect(apiMock.history).toHaveBeenCalledWith(expect.arrayContaining(["api-core", "API Core", "el api"]));
  });

  it("sin historia no hay sección", async () => {
    setup();
    expect(await screen.findByText("Postgres")).toBeInTheDocument();
    expect(screen.queryByText("Lo que dejó de ser verdad")).not.toBeInTheDocument();
  });

  it("enseña cada hecho con su procedencia, lo dudoso marcado", async () => {
    setup();
    expect(await screen.findByText("Postgres")).toBeInTheDocument();
    expect(screen.getByText(/Un hecho con la confianza baja/)).toBeInTheDocument();
    expect(screen.getAllByText(/acme · destilado/).length).toBeGreaterThan(0);
    expect(screen.getByText(/sin proyecto · destilado/)).toBeInTheDocument();
    expect(screen.getByText("API Core · api-core")).toBeInTheDocument();
  });

  it("navega a la otra entidad desde un hecho saliente y desde uno entrante", async () => {
    const p = setup();
    await userEvent.click(await screen.findByRole("button", { name: /Postgres/ }));
    expect(p.onNavigate).toHaveBeenCalledWith("postgres");
    await userEvent.click(screen.getByRole("button", { name: "PWA" }));
    expect(p.onNavigate).toHaveBeenCalledWith("pwa");
  });

  it("olvidar pide un segundo clic", async () => {
    apiMock.forgetFact.mockResolvedValue(undefined);
    const p = setup();
    await screen.findByText("Postgres");
    const [first] = screen.getAllByRole("button", { name: "Olvidar este hecho" });
    await userEvent.click(first);
    expect(apiMock.forgetFact).not.toHaveBeenCalled();
    await userEvent.click(screen.getByRole("button", { name: "Confirmar: olvidar este hecho" }));
    await waitFor(() => expect(apiMock.forgetFact).toHaveBeenCalledTimes(1));
    expect(p.onChanged).toHaveBeenCalled();
  });

  it("confirma un hecho dudoso", async () => {
    apiMock.confirmFact.mockResolvedValue(undefined);
    setup();
    await userEvent.click(await screen.findByRole("button", { name: "Sigue siendo cierto" }));
    expect(apiMock.confirmFact).toHaveBeenCalledWith("f2");
  });

  it("fusiona con otra entidad por su nombre visible y navega a ella", async () => {
    apiMock.merge.mockResolvedValue("backend");
    const p = setup();
    await userEvent.click(await screen.findByRole("button", { name: /Es lo mismo que/ }));
    await userEvent.type(screen.getByPlaceholderText("Nombre de la otra entidad"), "Backend");
    await userEvent.click(screen.getByRole("button", { name: "Fusionar" }));
    await waitFor(() => expect(apiMock.merge).toHaveBeenCalledWith("api core", "backend"));
    expect(p.onNavigate).toHaveBeenCalledWith("backend");
  });

  it("separa un alias", async () => {
    apiMock.unmerge.mockResolvedValue(true);
    const p = setup();
    await userEvent.click(await screen.findByRole("button", { name: "Separar «el api»" }));
    expect(apiMock.unmerge).toHaveBeenCalledWith("el api");
    await waitFor(() => expect(p.onChanged).toHaveBeenCalled());
  });
});
