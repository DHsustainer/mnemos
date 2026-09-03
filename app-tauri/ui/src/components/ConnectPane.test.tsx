import { describe, expect, it, vi, beforeEach } from "vitest";
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

const invokeMock = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke: invokeMock }));

import ConnectPane from "./ConnectPane";

const clients = [
  {
    id: "cursor",
    name: "Cursor",
    blurb: "Editor con IA.",
    supports_remote: true,
    config_path: "/home/u/.cursor/mcp.json",
    app_present: true,
    installed: false,
    installed_as: null,
  },
  {
    id: "zed",
    name: "Zed",
    blurb: "Editor.",
    supports_remote: false,
    config_path: "/home/u/.config/zed/settings.json",
    app_present: false,
    installed: false,
    installed_as: null,
  },
  {
    id: "claude-code",
    name: "Claude Code",
    blurb: "CLI de Anthropic.",
    supports_remote: true,
    config_path: "/home/u/.claude.json",
    app_present: true,
    installed: true,
    installed_as: "local",
  },
];

const httpOff = {
  running: false,
  host: "127.0.0.1",
  port: 3001,
  url: null,
  api_key: null,
  autostart: false,
};

function mockBackend(overrides: Partial<Record<string, unknown>> = {}) {
  invokeMock.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
    if (cmd in overrides) {
      const v = overrides[cmd];
      return typeof v === "function" ? (v as (a?: unknown) => unknown)(args) : v;
    }
    switch (cmd) {
      case "mcp_clients_status":
        return { binary: "/usr/local/bin/mnemos", clients };
      case "http_status":
        return httpOff;
      case "mcp_client_snippet":
        return `{"mcpServers":{"mnemos":{"command":"/usr/local/bin/mnemos"}}}`;
      case "mcp_client_install":
        return "/home/u/.cursor/mcp.json";
      case "mcp_client_uninstall":
        return true;
      case "http_start":
        return { ...httpOff, running: true, url: "http://127.0.0.1:3001", port: args?.port ?? 3001 };
      case "http_stop":
        return httpOff;
      default:
        throw new Error(`unexpected invoke: ${cmd}`);
    }
  });
}

describe("<ConnectPane />", () => {
  beforeEach(() => {
    invokeMock.mockReset();
  });

  it("no consulta nada hasta que la app ha arrancado", () => {
    mockBackend();
    render(<ConnectPane disabled={true} />);
    expect(invokeMock).not.toHaveBeenCalled();
  });

  it("lista los clientes, conectados primero, con su estado", async () => {
    mockBackend();
    render(<ConnectPane disabled={false} />);
    await screen.findByText("Claude Code");
    const names = screen
      .getAllByText(/^(Claude Code|Cursor|Zed)$/)
      .map((el) => el.textContent);
    expect(names).toEqual(["Claude Code", "Cursor", "Zed"]);
    expect(screen.getByText("conectado")).toBeInTheDocument();
    expect(screen.getByText("detectado")).toBeInTheDocument();
    expect(screen.getByText("no detectado")).toBeInTheDocument();
    expect(screen.getByText("1 de 3 clientes conectados")).toBeInTheDocument();
  });

  it("Conectar escribe la entrada local en el cliente y refresca", async () => {
    mockBackend();
    render(<ConnectPane disabled={false} />);
    const row = (await screen.findByText("Cursor")).closest("div.space-y-2")!;
    await userEvent.click(within(row as HTMLElement).getByRole("button", { name: /Conectar/ }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("mcp_client_install", {
        client: "cursor",
        binary: "/usr/local/bin/mnemos",
        url: null,
        apiKey: null,
      })
    );
    // Tras instalar se vuelve a pedir el estado.
    expect(invokeMock.mock.calls.filter((c) => c[0] === "mcp_clients_status").length).toBe(2);
  });

  it("en modo HTTP manda la URL del servidor y deshabilita a quien no lo admite", async () => {
    mockBackend();
    render(<ConnectPane disabled={false} />);
    await screen.findByText("Cursor");
    await userEvent.click(screen.getByRole("tab", { name: "Por HTTP" }));
    expect(
      screen.getByText(/El servidor está apagado/)
    ).toBeInTheDocument();

    const zed = screen.getByText("Zed").closest("div.space-y-2")!;
    expect(within(zed as HTMLElement).getByRole("button", { name: /Conectar/ })).toBeDisabled();

    const cursor = screen.getByText("Cursor").closest("div.space-y-2")!;
    await userEvent.click(within(cursor as HTMLElement).getByRole("button", { name: /Conectar/ }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("mcp_client_install", {
        client: "cursor",
        binary: null,
        url: "http://127.0.0.1:3001/mcp",
        apiKey: null,
      })
    );
  });

  it("el interruptor enciende el servidor y muestra dónde escucha", async () => {
    mockBackend();
    render(<ConnectPane disabled={false} />);
    await screen.findByText("Apagado");
    await userEvent.click(screen.getByRole("switch", { name: "Servidor HTTP" }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("http_start", { port: 3001, apiKey: null })
    );
    expect(await screen.findByText("http://127.0.0.1:3001")).toBeInTheDocument();
  });

  it("sin binario avisa y no deja conectar en local", async () => {
    mockBackend({ mcp_clients_status: { binary: null, clients } });
    render(<ConnectPane disabled={false} />);
    expect(await screen.findByText("No encuentro el CLI mnemos")).toBeInTheDocument();
    const cursor = screen.getByText("Cursor").closest("div.space-y-2")!;
    expect(within(cursor as HTMLElement).getByRole("button", { name: /Conectar/ })).toBeDisabled();
  });

  it("muestra el error del backend en vez de tragárselo", async () => {
    mockBackend({
      mcp_client_install: () => {
        throw new Error("Error: /home/u/.cursor/mcp.json: no se pudo leer como JSON");
      },
    });
    render(<ConnectPane disabled={false} />);
    const cursor = (await screen.findByText("Cursor")).closest("div.space-y-2")!;
    await userEvent.click(within(cursor as HTMLElement).getByRole("button", { name: /Conectar/ }));
    expect(await screen.findByText(/no se pudo leer como JSON/)).toBeInTheDocument();
  });
});
