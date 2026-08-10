import { useEffect, useMemo, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Check, Plug, RotateCw } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Separator } from "@/components/ui/separator";
import { Switch } from "@/components/ui/switch";
import { Field, PAGE_INSET_X, Section } from "@/components/ui/layout";
import { SegmentedControl } from "@/components/ui/segmented-control";
import { ErrorState, LoaderPanel } from "@/components/ui/states";
import { friendlyError } from "@/lib/errors";
import Maintenance from "./Maintenance";

/*
  Radix reserva la cadena vacía en `SelectItem` para "sin selección", así que
  un valor vacío necesita un centinela propio. Se traduce en la frontera: el
  config sigue guardando `null`, no este literal.
*/
const NONE = "__none__";

/** Un proveedor LLM tal como lo serializa `ProviderConfig`
 *  (crates/llm-router/src/config.rs). `extra` son pares sueltos que algunos
 *  proveedores usan (p. ej. `name` en openai-compat) — se preservan tal cual
 *  aunque el formulario no los edite. */
interface ProviderEntry {
  api_key?: string | null;
  api_key_env?: string | null;
  base_url?: string | null;
  extra?: Record<string, string>;
  // `updateProvider` escribe por nombre de campo dinámico (viene de un prop
  // `onChange(field, value)` compartido entre inputs) — de ahí la firma abierta,
  // en vez de forzar cada call site a acotar el literal.
  [field: string]: string | Record<string, string> | null | undefined;
}

/** `AppConfig` tal como lo serializa serde (crates/mnemos-core/src/config.rs).
 *  No todos los campos se editan desde el formulario — `mcp_servers`,
 *  `second_brain_roots`, `webhooks`, etc. viajan intactos vía spread cuando se
 *  guarda, así que siguen siendo `unknown` en vez de inventarles una forma que
 *  este componente no usa. */
interface Cfg {
  identity: string;
  llm: {
    default?: string | null;
    fallback?: string | null;
    providers: Record<string, ProviderEntry>;
  };
  consolidation_model?: string | null;
  local_llm?: {
    enabled: boolean;
    command?: string | null;
    args?: string[];
    base_url?: string | null;
    startup_timeout_secs?: number;
  };
  mnemos?: Record<string, unknown>;
  embedder?: Record<string, unknown>;
  [key: string]: unknown;
}

/**
 * Catálogo de proveedores. `id` es la clave que espera `llm-router`
 * (`crates/llm-router/src/router.rs`), así que lo que se guarda aquí es
 * directamente lo que el router sabe instanciar — no hay traducción intermedia
 * que se pueda desincronizar.
 */
interface ProviderSpec {
  readonly id: string;
  readonly name: string;
  readonly blurb: string;
  /** Local = no necesita clave, solo una URL donde escuchar. */
  readonly local?: boolean;
  readonly defaultKeyEnv?: string;
  readonly defaultBaseUrl?: string;
  readonly models: readonly string[];
  readonly accent: "hot" | "warm" | "cold" | "success";
}

const PROVIDERS: readonly ProviderSpec[] = [
  {
    id: "anthropic",
    name: "Claude",
    blurb: "Anthropic — Claude Opus, Sonnet y Haiku.",
    defaultKeyEnv: "ANTHROPIC_API_KEY",
    models: ["claude-opus-4-6", "claude-sonnet-4-6", "claude-haiku-4-5"],
    accent: "warm",
  },
  {
    id: "openai",
    name: "OpenAI",
    blurb: "GPT y modelos de razonamiento.",
    defaultKeyEnv: "OPENAI_API_KEY",
    models: ["gpt-5", "gpt-5-mini", "o4-mini"],
    accent: "success",
  },
  {
    id: "google",
    name: "Gemini",
    blurb: "Google — familia Gemini.",
    defaultKeyEnv: "GEMINI_API_KEY",
    models: ["gemini-2.5-pro", "gemini-2.5-flash"],
    accent: "cold",
  },
  {
    id: "ollama",
    name: "Modelos locales",
    blurb: "Ollama en tu máquina. Sin clave y sin coste por token.",
    local: true,
    defaultBaseUrl: "http://localhost:11434",
    models: ["llama3.1", "qwen2.5-coder", "mistral"],
    accent: "hot",
  },
  {
    id: "openai-compat",
    name: "opencode go",
    blurb:
      "Cualquier servidor con API compatible con OpenAI: opencode go, LM Studio, vLLM, un proxy propio.",
    local: true,
    defaultBaseUrl: "http://localhost:4096/v1",
    defaultKeyEnv: "OPENCODE_API_KEY",
    models: [],
    accent: "cold",
  },
];

/** Un proveedor cuenta como conectado cuando tiene con qué autenticarse o a
 *  dónde llamar. Se mira el config, no la red: probar la conexión de verdad
 *  necesita una llamada que el backend todavía no expone. */
function isConfigured(p: ProviderSpec, cfg: any): boolean {
  const entry = cfg?.llm?.providers?.[p.id];
  if (!entry) return false;
  if (p.local) return Boolean(entry.base_url);
  return Boolean(entry.api_key || entry.api_key_env);
}

function ProviderCard({
  spec,
  entry,
  onChange,
  onDisconnect,
}: {
  spec: ProviderSpec;
  entry: any | undefined;
  onChange: (field: string, value: string) => void;
  onDisconnect: () => void;
}) {
  const connected = Boolean(
    entry && (spec.local ? entry.base_url : entry.api_key || entry.api_key_env)
  );

  return (
    <div className="space-y-3 py-4">
      <div className="flex items-start justify-between gap-4">
        <div className="min-w-0 space-y-0.5">
          <div className="flex items-center gap-2">
            <span
              className="size-2 rounded-full"
              style={{ background: `hsl(var(--${spec.accent}))` }}
            />
            <span className="text-sm font-medium text-text">{spec.name}</span>
            {connected ? (
              <Badge variant="success">
                <Check size={10} />
                conectado
              </Badge>
            ) : (
              <Badge variant="neutral">sin configurar</Badge>
            )}
          </div>
          <p className="text-xs leading-relaxed text-text-dim">{spec.blurb}</p>
        </div>
        {entry ? (
          <Button variant="text" size="sm" onClick={onDisconnect}>
            Quitar
          </Button>
        ) : (
          <Button
            variant="secondary"
            size="sm"
            onClick={() =>
              onChange(
                spec.local ? "base_url" : "api_key_env",
                spec.local ? spec.defaultBaseUrl ?? "" : spec.defaultKeyEnv ?? ""
              )
            }
          >
            <Plug size={13} />
            Conectar
          </Button>
        )}
      </div>

      {entry && (
        <div className="grid gap-3 sm:grid-cols-2">
          {spec.local ? (
            <Field label="URL del servidor" hint="Dónde escucha el modelo.">
              <Input
                value={entry.base_url ?? ""}
                placeholder={spec.defaultBaseUrl}
                onChange={(e) => onChange("base_url", e.target.value)}
              />
            </Field>
          ) : (
            <Field
              label="Variable de entorno"
              hint="Recomendado: la clave no se guarda en el config."
            >
              <Input
                value={entry.api_key_env ?? ""}
                placeholder={spec.defaultKeyEnv}
                onChange={(e) => onChange("api_key_env", e.target.value)}
              />
            </Field>
          )}

          <Field
            label={spec.local ? "Clave (si la pide)" : "Clave literal"}
            hint={
              spec.local
                ? "La mayoría de servidores locales no la necesitan."
                : "Se guarda en claro en el config. Prefiere la variable."
            }
          >
            <Input
              type="password"
              value={entry.api_key ?? ""}
              placeholder="—"
              onChange={(e) => onChange("api_key", e.target.value)}
            />
          </Field>

          {!spec.local && (
            <Field label="Base URL" hint="Solo si usas un proxy o una región.">
              <Input
                value={entry.base_url ?? ""}
                placeholder="por defecto"
                onChange={(e) => onChange("base_url", e.target.value)}
              />
            </Field>
          )}
        </div>
      )}
    </div>
  );
}

export default function SettingsPane({ disabled }: { disabled: boolean }) {
  const [cfg, setCfg] = useState<Cfg | null>(null);
  const [raw, setRaw] = useState("");
  const [status, setStatus] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [mode, setMode] = useState<
    "providers" | "general" | "maintenance" | "json"
  >("providers");

  async function load() {
    try {
      const c = await invoke<Cfg>("get_config");
      setCfg(c);
      setRaw(JSON.stringify(c, null, 2));
    } catch (e) {
      setError(friendlyError(e));
    }
  }

  useEffect(() => {
    if (!disabled) load();
  }, [disabled]);

  async function save() {
    setStatus(null);
    setError(null);
    let body: Cfg;
    if (!cfg) return;
    if (mode === "json") {
      try {
        body = JSON.parse(raw);
      } catch (e) {
        setError(`El JSON no es válido: ${e}`);
        return;
      }
    } else {
      body = cfg;
    }
    setSaving(true);
    try {
      await invoke("save_config", { config: body });
      setStatus("Guardado. El agente se reinició con la nueva configuración.");
      await load();
    } catch (e) {
      setError(`No se pudo guardar: ${friendlyError(e)}`);
    } finally {
      setSaving(false);
    }
  }

  function updateProvider(id: string, field: string, value: string) {
    setCfg((prev) => {
      if (!prev) return prev;
      const providers = { ...(prev.llm?.providers ?? {}) };
      const next = { ...(providers[id] ?? {}), [field]: value };
      // Un campo vacío se borra en vez de guardarse como "": así el config no
      // acumula claves muertas que luego confunden al leerlo.
      if (!value) delete next[field];
      providers[id] = next;
      return { ...prev, llm: { ...prev.llm, providers } };
    });
  }

  function removeProvider(id: string) {
    setCfg((prev) => {
      if (!prev) return prev;
      const providers = { ...(prev.llm?.providers ?? {}) };
      delete providers[id];
      return { ...prev, llm: { ...prev.llm, providers } };
    });
  }

  // Modelos ofrecidos en los desplegables: los del catálogo de cada proveedor
  // conectado, más lo que ya hubiera configurado (que puede ser un modelo local
  // con un nombre que no está en ninguna lista).
  const modelOptions = useMemo(() => {
    if (!cfg) return [];
    const out = new Set<string>();
    for (const p of PROVIDERS) {
      if (!isConfigured(p, cfg)) continue;
      for (const m of p.models) out.add(`${p.id}/${m}`);
    }
    for (const v of [cfg.llm?.default, cfg.llm?.fallback]) {
      if (v) out.add(v);
    }
    return [...out].sort();
  }, [cfg]);

  if (!cfg) return <LoaderPanel label="Cargando configuración" />;

  const connectedCount = PROVIDERS.filter((p) => isConfigured(p, cfg)).length;

  return (
    <div className="flex h-full flex-col">
      <div
        className={`flex shrink-0 flex-wrap items-center gap-3 border-b border-border py-2.5 ${PAGE_INSET_X}`}
      >
        <SegmentedControl
          value={mode}
          onChange={setMode}
          options={[
            { value: "providers", label: "Proveedores" },
            { value: "general", label: "General" },
            { value: "maintenance", label: "Mantenimiento" },
            { value: "json", label: "JSON" },
          ]}
        />
        <span className="text-xs text-text-dim">
          {connectedCount} de {PROVIDERS.length} conectados
        </span>
        <div className="ml-auto flex items-center gap-2">
          <Button variant="ghost" size="icon-sm" onClick={load} title="Recargar">
            <RotateCw size={14} />
          </Button>
          {mode !== "maintenance" && (
            <Button onClick={save} disabled={saving}>
              {saving ? "Guardando…" : "Guardar y reiniciar"}
            </Button>
          )}
        </div>
      </div>

      <div className={`min-h-0 flex-1 overflow-y-auto py-5 ${PAGE_INSET_X}`}>
        <div className="mx-auto max-w-2xl space-y-8">
          {error && <ErrorState title="Configuración" detail={error} />}
          {status && (
            <div className="flex items-center gap-2 text-xs text-success">
              <Check size={13} />
              {status}
            </div>
          )}

          {mode === "providers" && (
            <>
              <Section
                title="Modelos"
                description="Cuál se usa por defecto y a cuál caer si el primero falla."
              >
                <div className="grid gap-3 sm:grid-cols-2">
                  <Field label="Modelo por defecto">
                    <Select
                      value={cfg.llm?.default ?? NONE}
                      onValueChange={(v) =>
                        setCfg({
                          ...cfg,
                          llm: { ...cfg.llm, default: v === NONE ? null : v },
                        })
                      }
                    >
                      <SelectTrigger>
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        <SelectItem value={NONE}>— sin definir —</SelectItem>
                        {modelOptions.map((m) => (
                          <SelectItem key={m} value={m}>
                            {m}
                          </SelectItem>
                        ))}
                      </SelectContent>
                    </Select>
                  </Field>
                  <Field label="Modelo de respaldo">
                    <Select
                      value={cfg.llm?.fallback ?? NONE}
                      onValueChange={(v) =>
                        setCfg({
                          ...cfg,
                          llm: { ...cfg.llm, fallback: v === NONE ? null : v },
                        })
                      }
                    >
                      <SelectTrigger>
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        <SelectItem value={NONE}>— sin definir —</SelectItem>
                        {modelOptions.map((m) => (
                          <SelectItem key={m} value={m}>
                            {m}
                          </SelectItem>
                        ))}
                      </SelectContent>
                    </Select>
                  </Field>
                </div>
                {modelOptions.length === 0 && (
                  <p className="text-xs text-text-dim">
                    Conecta un proveedor abajo para poder elegir modelo.
                  </p>
                )}
              </Section>

              <Section
                title="Proveedores"
                description="Cada uno guarda dónde llamar y con qué autenticarse. Lo que se escribe aquí es lo que el router usa tal cual."
              >
                <div>
                  {PROVIDERS.map((spec, i) => (
                    <div key={spec.id}>
                      {/* Un solo filete entre tarjetas, nunca antes de la
                          primera: el sistema separa por espacio y sólo cae al
                          borde cuando la lista lo pide de verdad. */}
                      {i > 0 && <Separator />}
                      <ProviderCard
                        spec={spec}
                        entry={cfg.llm?.providers?.[spec.id]}
                        onChange={(f, v) => updateProvider(spec.id, f, v)}
                        onDisconnect={() => removeProvider(spec.id)}
                      />
                    </div>
                  ))}
                </div>
              </Section>
            </>
          )}

          {mode === "general" && (
            <Section
              title="Identidad"
              description="Cómo se llama el agente y con qué modelo consolida en segundo plano."
            >
              <div className="grid gap-3 sm:grid-cols-2">
                <Field label="Nombre">
                  <Input
                    value={cfg.identity ?? ""}
                    onChange={(e) =>
                      setCfg({ ...cfg, identity: e.target.value })
                    }
                  />
                </Field>
                <Field
                  label="Modelo de consolidación"
                  hint="Apúntalo a un modelo local para que consolidar no toque una API de pago."
                >
                  <Select
                    value={cfg.consolidation_model ?? NONE}
                    onValueChange={(v) =>
                      setCfg({
                        ...cfg,
                        consolidation_model: v === NONE ? null : v,
                      })
                    }
                  >
                    <SelectTrigger>
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      <SelectItem value={NONE}>
                        — usar el modelo por defecto —
                      </SelectItem>
                      {modelOptions.map((m) => (
                        <SelectItem key={m} value={m}>
                          {m}
                        </SelectItem>
                      ))}
                    </SelectContent>
                  </Select>
                </Field>
              </div>
            </Section>
          )}

          {mode === "general" && (
            <Section
              title="Motor LLM local"
              description="Un motor OpenAI-compatible en esta misma máquina (llama.cpp, colibrì, vLLM…), sin nube ni clave. Distinto del proveedor «Modelos locales» de arriba: ese apunta a Ollama vía llm.providers; esto es local_llm — Mnemos lo descubre solo, y opcionalmente lo arranca y lo supervisa."
            >
              <div className="flex items-center gap-3">
                <Switch
                  checked={cfg.local_llm?.enabled ?? false}
                  onCheckedChange={(enabled) =>
                    setCfg({
                      ...cfg,
                      local_llm: { ...cfg.local_llm, enabled },
                    })
                  }
                />
                <span className="text-sm text-text">
                  {cfg.local_llm?.enabled ? "Activado" : "Desactivado"}
                </span>
              </div>
              {cfg.local_llm?.enabled && (
                <div className="grid gap-3 sm:grid-cols-2">
                  <Field
                    label="Base URL"
                    hint="Vacío = probar los puertos habituales (llama.cpp 8080, colibrì 8000, vLLM 8001, Ollama 11434, LM Studio 1234)."
                  >
                    <Input
                      value={cfg.local_llm?.base_url ?? ""}
                      placeholder="autodescubrir"
                      onChange={(e) =>
                        setCfg({
                          ...cfg,
                          local_llm: {
                            ...cfg.local_llm!,
                            base_url: e.target.value || null,
                          },
                        })
                      }
                    />
                  </Field>
                  <Field
                    label="Comando"
                    hint="Solo si quieres que Mnemos ARRANQUE el motor cuando no encuentre ninguno — vacío = solo engancharse a uno que ya esté corriendo, nunca lanzar nada."
                  >
                    <Input
                      value={cfg.local_llm?.command ?? ""}
                      placeholder="p. ej. llama-server"
                      onChange={(e) =>
                        setCfg({
                          ...cfg,
                          local_llm: {
                            ...cfg.local_llm!,
                            command: e.target.value || null,
                          },
                        })
                      }
                    />
                  </Field>
                  <Field
                    label="Argumentos"
                    hint="Separados por espacios. Solo se usan si hay comando."
                  >
                    <Input
                      value={(cfg.local_llm?.args ?? []).join(" ")}
                      placeholder="-m /modelos/qwen3-8b.gguf --port 8080"
                      onChange={(e) =>
                        setCfg({
                          ...cfg,
                          local_llm: {
                            ...cfg.local_llm!,
                            args: e.target.value.split(/\s+/).filter(Boolean),
                          },
                        })
                      }
                    />
                  </Field>
                  <Field
                    label="Timeout de arranque (segundos)"
                    hint="Cuánto esperar a que el modelo cargue antes de rendirse."
                  >
                    <Input
                      type="number"
                      min={1}
                      value={cfg.local_llm?.startup_timeout_secs ?? 120}
                      onChange={(e) =>
                        setCfg({
                          ...cfg,
                          local_llm: {
                            ...cfg.local_llm!,
                            startup_timeout_secs:
                              parseInt(e.target.value, 10) || 120,
                          },
                        })
                      }
                    />
                  </Field>
                </div>
              )}
              <p className="text-xs text-text-dim">
                Regla de oro: si el motor ya estaba corriendo, Mnemos se
                engancha y no lo mata al salir — solo para el que arrancó él
                mismo.
              </p>
            </Section>
          )}

          {mode === "maintenance" && <Maintenance />}

          {mode === "json" && (
            <Section
              title="Configuración en crudo"
              description="Para lo que el formulario no cubre. Se valida al guardar."
            >
              <textarea
                value={raw}
                onChange={(e) => setRaw(e.target.value)}
                spellCheck={false}
                className="h-[58vh] w-full rounded-md border border-border bg-bg p-3 font-mono text-xs text-text focus:border-warm focus:outline-none"
              />
            </Section>
          )}
        </div>
      </div>
    </div>
  );
}
