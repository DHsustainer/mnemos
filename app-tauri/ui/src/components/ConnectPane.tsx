import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import {
  Check,
  ChevronDown,
  ChevronUp,
  Globe,
  Plug,
  RotateCw,
  Sparkles,
  Unplug,
} from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { CodeBlock } from "@/components/ui/code-block";
import { Input } from "@/components/ui/input";
import { Field, PAGE_INSET_X, PaneHeader, Section } from "@/components/ui/layout";
import { SegmentedControl } from "@/components/ui/segmented-control";
import { Separator } from "@/components/ui/separator";
import { ErrorState, LoaderPanel } from "@/components/ui/states";
import { Switch } from "@/components/ui/switch";
import { friendlyError } from "@/lib/errors";

/*
  Conectar: Mnemos con cualquier IA.

  Hasta aquí, enchufar Mnemos a un cliente era copiar un JSON del README al fichero
  correcto de cada app — con su forma propia cada una — y reiniciarla. Este panel
  hace las dos cosas que faltaban para que "funciona con cualquier IA" sea verdad
  sin salir de la ventana:

  1. **Clientes de esta máquina** (Claude Code, Cursor, Codex, Gemini, OpenCode,
     VS Code, Zed…): un botón que escribe la entrada en el config del cliente,
     fusionándola con lo que ya hubiera (ver `crates/mnemos-core/src/mcp_clients.rs`).
  2. **Acceso remoto**: un interruptor que enciende el servidor HTTP en este mismo
     proceso — REST en `/v1` y MCP por HTTP en `/mcp` — para todo lo que no puede
     lanzar un proceso local: ChatGPT, claude.ai, Gemini, n8n, o un Cursor en otra
     máquina.
*/

type ClientStatus = {
  id: string;
  name: string;
  blurb: string;
  supports_remote: boolean;
  config_path: string | null;
  app_present: boolean;
  installed: boolean;
  installed_as: "local" | "remote" | "unknown" | null;
};

type ClientsReport = { binary: string | null; clients: ClientStatus[] };

type HttpStatus = {
  running: boolean;
  host: string;
  port: number;
  url: string | null;
  api_key: string | null;
  autostart: boolean;
};

type Mode = "local" | "remote";

function randomKey(): string {
  const bytes = new Uint8Array(24);
  crypto.getRandomValues(bytes);
  return Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
}

// ── Acceso remoto ─────────────────────────────────────────────────────────────

function RemoteAccess({
  status,
  onChange,
}: {
  status: HttpStatus;
  onChange: (s: HttpStatus) => void;
}) {
  const [port, setPort] = useState(String(status.port));
  const [key, setKey] = useState(status.api_key ?? "");
  const [autostart, setAutostart] = useState(status.autostart);
  const [busy, setBusy] = useState(false);
  const [saved, setSaved] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    setPort(String(status.port));
    setKey(status.api_key ?? "");
    setAutostart(status.autostart);
  }, [status.port, status.api_key, status.autostart]);

  const portNum = parseInt(port, 10);
  const portOk = Number.isInteger(portNum) && portNum > 0 && portNum < 65536;
  const dirty =
    portNum !== status.port ||
    (key || null) !== (status.api_key || null) ||
    autostart !== status.autostart;

  async function toggle(on: boolean) {
    setBusy(true);
    setError(null);
    try {
      const next = on
        ? await invoke<HttpStatus>("http_start", {
            port: portOk ? portNum : null,
            apiKey: key || null,
          })
        : await invoke<HttpStatus>("http_stop");
      onChange(next);
    } catch (e) {
      setError(friendlyError(e));
    } finally {
      setBusy(false);
    }
  }

  async function save() {
    if (!portOk) return;
    setBusy(true);
    setError(null);
    try {
      await invoke("http_save_settings", {
        port: portNum,
        apiKey: key || null,
        autostart,
      });
      setSaved(true);
      setTimeout(() => setSaved(false), 1800);
      // Si está en marcha con otros parámetros, relanzar para que lo guardado sea
      // lo que escucha — un interruptor que dice "3001" y escucha en 3002 miente.
      if (status.running && (portNum !== status.port || (key || null) !== (status.api_key || null))) {
        await invoke<HttpStatus>("http_stop");
        onChange(
          await invoke<HttpStatus>("http_start", { port: portNum, apiKey: key || null })
        );
      } else {
        onChange(await invoke<HttpStatus>("http_status"));
      }
    } catch (e) {
      setError(friendlyError(e));
    } finally {
      setBusy(false);
    }
  }

  const base = status.url ?? `http://127.0.0.1:${portOk ? portNum : status.port}`;

  return (
    <Section
      title="Acceso remoto"
      description="Un servidor HTTP en esta misma app: MCP en /mcp para clientes que no pueden lanzar procesos (ChatGPT, claude.ai, Gemini, n8n…) y REST en /v1 para cualquier otra cosa."
    >
      <div className="flex items-center gap-3">
        <Switch
          checked={status.running}
          disabled={busy}
          onCheckedChange={toggle}
          aria-label="Servidor HTTP"
        />
        <div className="flex items-center gap-2 text-sm">
          <span
            className={`size-1.5 rounded-full ${
              status.running ? "bg-success" : "bg-text-dim"
            }`}
          />
          {status.running ? (
            <span className="text-text">
              Escuchando en <span className="font-mono text-xs">{status.url}</span>
            </span>
          ) : (
            <span className="text-text-muted">Apagado</span>
          )}
        </div>
      </div>

      {error && <ErrorState title="Servidor HTTP" detail={error} />}

      <div className="grid gap-3 sm:grid-cols-2">
        <Field label="Puerto" hint="Solo escucha en 127.0.0.1. Para salir de la máquina, un túnel (cloudflared, tailscale).">
          <Input
            inputMode="numeric"
            value={port}
            onChange={(e) => setPort(e.target.value.replace(/\D/g, ""))}
            aria-invalid={!portOk}
          />
        </Field>
        <Field
          label="Clave de API"
          hint="Vacía = sin autenticación. Se manda como Bearer o X-Api-Key."
        >
          <div className="flex gap-1.5">
            <Input
              value={key}
              onChange={(e) => setKey(e.target.value)}
              placeholder="sin clave"
              className="font-mono text-xs"
              spellCheck={false}
            />
            <Button
              variant="secondary"
              size="sm"
              type="button"
              onClick={() => setKey(randomKey())}
              title="Generar una clave aleatoria"
            >
              <Sparkles />
              Generar
            </Button>
          </div>
        </Field>
      </div>

      <div className="flex flex-wrap items-center gap-3">
        <label className="flex cursor-pointer items-center gap-2 text-sm text-text">
          <Switch checked={autostart} onCheckedChange={setAutostart} />
          Encender al abrir Mnemos
        </label>
        <div className="ml-auto flex items-center gap-2">
          {saved && (
            <span className="flex items-center gap-1 text-xs text-success">
              <Check size={12} /> Guardado
            </span>
          )}
          <Button
            variant={dirty ? "default" : "secondary"}
            size="sm"
            disabled={busy || !portOk || !dirty}
            onClick={save}
          >
            Guardar
          </Button>
        </div>
      </div>

      <div className="grid gap-3 sm:grid-cols-2">
        <CodeBlock label="MCP (Streamable HTTP)" code={`${base}/mcp`} compact />
        <CodeBlock label="REST" code={`${base}/v1`} compact />
      </div>
    </Section>
  );
}

// ── Clientes locales ──────────────────────────────────────────────────────────

function ClientRow({
  client,
  mode,
  binary,
  http,
  onChanged,
}: {
  client: ClientStatus;
  mode: Mode;
  binary: string | null;
  http: HttpStatus;
  onChanged: () => void;
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [snippet, setSnippet] = useState<string | null>(null);
  const [showSnippet, setShowSnippet] = useState(false);

  const remoteArgs = {
    binary: null,
    url: `http://127.0.0.1:${http.port}/mcp`,
    apiKey: http.api_key,
  };
  const localArgs = { binary, url: null, apiKey: null };
  const args = mode === "remote" ? remoteArgs : localArgs;
  const canDo = mode === "remote" ? client.supports_remote : Boolean(binary);

  async function install() {
    setBusy(true);
    setError(null);
    try {
      await invoke<string>("mcp_client_install", { client: client.id, ...args });
      onChanged();
    } catch (e) {
      setError(friendlyError(e));
    } finally {
      setBusy(false);
    }
  }

  async function uninstall() {
    setBusy(true);
    setError(null);
    try {
      await invoke<boolean>("mcp_client_uninstall", { client: client.id });
      onChanged();
    } catch (e) {
      setError(friendlyError(e));
    } finally {
      setBusy(false);
    }
  }

  async function toggleSnippet() {
    if (showSnippet) {
      setShowSnippet(false);
      return;
    }
    setError(null);
    try {
      setSnippet(await invoke<string>("mcp_client_snippet", { client: client.id, ...args }));
      setShowSnippet(true);
    } catch (e) {
      setError(friendlyError(e));
    }
  }

  // El snippet depende del modo: si cambia mientras está abierto, se recarga.
  useEffect(() => {
    if (!showSnippet) return;
    invoke<string>("mcp_client_snippet", { client: client.id, ...args })
      .then(setSnippet)
      .catch(() => setShowSnippet(false));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [mode, http.port, http.api_key]);

  const state = client.installed ? (
    <Badge variant="success">
      <Check size={10} />
      {client.installed_as === "remote" ? "conectado por HTTP" : "conectado"}
    </Badge>
  ) : client.app_present ? (
    <Badge variant="cold">detectado</Badge>
  ) : (
    <Badge variant="neutral">no detectado</Badge>
  );

  return (
    <div className="space-y-2 py-3">
      <div className="flex items-start justify-between gap-4">
        <div className="min-w-0 space-y-0.5">
          <div className="flex flex-wrap items-center gap-2">
            <span className="text-sm font-medium text-text">{client.name}</span>
            {state}
          </div>
          <p className="text-xs leading-relaxed text-text-dim">{client.blurb}</p>
          {client.config_path && (
            <p
              className="truncate font-mono text-[11px] text-text-dim"
              title={client.config_path}
            >
              {client.config_path}
            </p>
          )}
        </div>
        <div className="flex shrink-0 items-center gap-1.5">
          <Button
            variant="ghost"
            size="sm"
            onClick={toggleSnippet}
            title="Ver el fragmento de configuración"
            aria-expanded={showSnippet}
          >
            {showSnippet ? <ChevronUp /> : <ChevronDown />}
            Snippet
          </Button>
          {client.installed ? (
            <>
              <Button
                variant="secondary"
                size="sm"
                disabled={busy || !canDo}
                onClick={install}
                title="Reescribir la entrada con el modo elegido"
              >
                <RotateCw />
                Actualizar
              </Button>
              <Button variant="text" size="sm" disabled={busy} onClick={uninstall}>
                <Unplug />
                Quitar
              </Button>
            </>
          ) : (
            <Button
              size="sm"
              disabled={busy || !canDo}
              onClick={install}
              title={
                canDo
                  ? undefined
                  : mode === "remote"
                  ? `${client.name} no admite servidores por URL`
                  : "Falta el binario mnemos"
              }
            >
              <Plug />
              Conectar
            </Button>
          )}
        </div>
      </div>
      {error && <ErrorState title={client.name} detail={error} />}
      {showSnippet && snippet && <CodeBlock code={snippet} />}
    </div>
  );
}

// ── Panel ─────────────────────────────────────────────────────────────────────

export default function ConnectPane({ disabled }: { disabled: boolean }) {
  const [report, setReport] = useState<ClientsReport | null>(null);
  const [http, setHttp] = useState<HttpStatus | null>(null);
  const [mode, setMode] = useState<Mode>("local");
  const [binaryOverride, setBinaryOverride] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [generic, setGeneric] = useState<string | null>(null);

  const load = useCallback(async () => {
    setError(null);
    try {
      const [r, h] = await Promise.all([
        invoke<ClientsReport>("mcp_clients_status"),
        invoke<HttpStatus>("http_status"),
      ]);
      setReport(r);
      setHttp(h);
    } catch (e) {
      setError(friendlyError(e));
    }
  }, []);

  useEffect(() => {
    if (!disabled) load();
  }, [disabled, load]);

  const binary = binaryOverride.trim() || report?.binary || null;

  // Snippet genérico para lo que no está en la lista: siempre el formato
  // `mcpServers`, que es el que entiende casi todo lo nuevo.
  useEffect(() => {
    if (!report || !http) return;
    const args =
      mode === "remote"
        ? { binary: null, url: `http://127.0.0.1:${http.port}/mcp`, apiKey: http.api_key }
        : { binary, url: null, apiKey: null };
    if (mode === "local" && !binary) {
      setGeneric(null);
      return;
    }
    invoke<string>("mcp_client_snippet", { client: "generic", ...args })
      .then(setGeneric)
      .catch(() => setGeneric(null));
  }, [report, http, mode, binary]);

  if (!report || !http) {
    return error ? (
      <div className={`py-5 ${PAGE_INSET_X}`}>
        <ErrorState title="Conectar" detail={error} action={<Button variant="secondary" size="sm" onClick={load}>Reintentar</Button>} />
      </div>
    ) : (
      <LoaderPanel label="Buscando clientes" />
    );
  }

  const sorted = [...report.clients].sort(
    (a, b) =>
      Number(b.installed) - Number(a.installed) ||
      Number(b.app_present) - Number(a.app_present) ||
      a.name.localeCompare(b.name)
  );
  const connected = report.clients.filter((c) => c.installed).length;

  return (
    <div className="flex h-full flex-col">
      <PaneHeader title="Conectar" subtitle="Mnemos como memoria de cualquier IA">
        <span className="text-xs text-text-dim">
          {connected} de {report.clients.length} clientes conectados
        </span>
        <div className="ml-auto flex items-center gap-2">
          <Button variant="ghost" size="icon-sm" onClick={load} title="Volver a buscar">
            <RotateCw size={14} />
          </Button>
        </div>
      </PaneHeader>

      <div className={`min-h-0 flex-1 overflow-y-auto py-5 ${PAGE_INSET_X}`}>
        <div className="mx-auto max-w-2xl space-y-8">
          {error && <ErrorState title="Conectar" detail={error} />}

          <RemoteAccess status={http} onChange={setHttp} />

          <Section
            title="Clientes en esta máquina"
            description="Se escribe la entrada de Mnemos en el config de cada cliente, respetando lo que ya tuviera. Después hay que reiniciar el cliente."
          >
            <div className="flex flex-wrap items-center gap-3">
              <SegmentedControl
                value={mode}
                onChange={setMode}
                size="sm"
                options={[
                  { value: "local", label: "Proceso local", title: "El cliente lanza `mnemos mcp serve`" },
                  {
                    value: "remote",
                    label: "Por HTTP",
                    title: "El cliente habla con el servidor de arriba",
                  },
                ]}
              />
              {mode === "remote" && !http.running && (
                <span className="text-xs text-warning">
                  El servidor está apagado: el cliente no podrá conectar hasta encenderlo.
                </span>
              )}
            </div>

            {mode === "local" && (
              <div className="space-y-1.5">
                {binary ? (
                  <p className="flex items-center gap-1.5 text-xs text-text-dim">
                    <Globe size={12} />
                    Binario:{" "}
                    <span className="truncate font-mono text-text-muted" title={binary}>
                      {binary}
                    </span>
                  </p>
                ) : (
                  <ErrorState
                    title="No encuentro el CLI mnemos"
                    detail="Los clientes locales lanzan `mnemos mcp serve`. Instálalo con `curl -fsSL https://mnemos.danielherrera.pro/install | bash`, o indica aquí dónde está."
                  />
                )}
                <Field label="Ruta del binario (opcional)">
                  <Input
                    value={binaryOverride}
                    onChange={(e) => setBinaryOverride(e.target.value)}
                    placeholder={report.binary ?? "/usr/local/bin/mnemos"}
                    className="font-mono text-xs"
                    spellCheck={false}
                  />
                </Field>
              </div>
            )}

            <div>
              {sorted.map((c, i) => (
                <div key={c.id}>
                  {i > 0 && <Separator />}
                  <ClientRow
                    client={c}
                    mode={mode}
                    binary={binary}
                    http={http}
                    onChanged={load}
                  />
                </div>
              ))}
            </div>
          </Section>

          <Section
            title="Cualquier otro cliente"
            description="Mnemos habla MCP estándar. Si tu cliente no está arriba, este es el fragmento en el formato más común (mcpServers)."
          >
            {generic ? (
              <CodeBlock code={generic} />
            ) : (
              <p className="text-xs text-text-dim">
                Indica el binario arriba, o cambia a «Por HTTP», para generar el fragmento.
              </p>
            )}
            <CodeBlock
              label="Sin MCP — REST"
              code={`curl ${http.api_key ? `-H "Authorization: Bearer ${http.api_key}" ` : ""}"${
                http.url ?? `http://127.0.0.1:${http.port}`
              }/v1/search?q=proyecto"`}
              compact
            />
          </Section>
        </div>
      </div>
    </div>
  );
}
