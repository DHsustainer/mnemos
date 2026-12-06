import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { api } from "@/lib/api";
import Rail, { NAV_ITEMS, type View } from "@/components/Rail";
import BootRecovery from "@/components/BootRecovery";
import { LoaderPanel } from "@/components/ui/states";
import GraphView, { type GraphTarget } from "@/views/graph/GraphView";
import ReviewView from "@/views/ReviewView";
import SourcesView from "@/views/SourcesView";
import SettingsView from "@/views/SettingsView";

/*
  La app es donde se ve qué sabe Mnemos, de dónde lo sacó, y se corrige.
  Hablar con la memoria ya lo hacen los agentes (Claude, Hermes, OpenCode); aquí
  se mira y se arregla. Por eso el grafo es la pantalla de inicio.
*/

export default function App() {
  const [view, setView] = useState<View>("graph");
  const [booted, setBooted] = useState(false);
  const [bootError, setBootError] = useState<string | null>(null);
  const [graphTarget, setGraphTarget] = useState<GraphTarget | null>(null);
  const [reviewCount, setReviewCount] = useState(0);

  const attemptBoot = useCallback(() => {
    setBootError(null);
    invoke<string>("boot")
      .then(() => setBooted(true))
      .catch((e) => setBootError(String(e)));
  }, []);

  useEffect(() => {
    attemptBoot();
  }, [attemptBoot]);

  // El contador de la barra se refresca al cambiar de vista: es barato y es justo
  // cuando el usuario puede haber confirmado u olvidado algo.
  useEffect(() => {
    if (!booted) return;
    api
      .review()
      .then((r) => setReviewCount(r.length))
      .catch(() => setReviewCount(0));
  }, [booted, view]);

  // Ctrl/⌘+1…4 cambia de sección; el número es la posición en la barra.
  useEffect(() => {
    function onKey(e: KeyboardEvent) {
      if (!(e.ctrlKey || e.metaKey) || e.altKey || e.shiftKey) return;
      const n = parseInt(e.key, 10);
      if (!Number.isInteger(n) || n < 1 || n > NAV_ITEMS.length) return;
      e.preventDefault();
      setView(NAV_ITEMS[n - 1].id);
    }
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  // Sin `boot` no funciona nada (todo pasa por el mismo `App` de Rust): un arranque
  // fallido sustituye la app entera por la pantalla de recuperación.
  if (bootError) {
    return <BootRecovery error={bootError} onRetry={attemptBoot} />;
  }

  const openInGraph = (id: string) => {
    setGraphTarget({ id, nonce: Date.now() });
    setView("graph");
  };

  return (
    <div className="flex h-screen w-screen overflow-hidden">
      <Rail view={view} onChange={setView} booted={booted} reviewCount={reviewCount} />
      <main className="min-w-0 flex-1 overflow-hidden">
        {!booted ? (
          <LoaderPanel label="Abriendo la memoria" />
        ) : (
          <>
            {/* El grafo se mantiene montado: volver a él no recalcula el layout. */}
            <div className={view === "graph" ? "h-full" : "hidden"}>
              <GraphView target={graphTarget} />
            </div>
            {view === "review" && <ReviewView onOpenInGraph={openInGraph} />}
            {view === "sources" && <SourcesView booted={booted} />}
            {view === "settings" && <SettingsView booted={booted} />}
          </>
        )}
      </main>
    </div>
  );
}
