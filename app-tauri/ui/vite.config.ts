import { defineConfig } from "vitest/config";
import react from "@vitejs/plugin-react";
import path from "node:path";

export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  resolve: {
    // shadcn genera sus componentes importando por `@/`. El alias tiene que
    // estar aquí y en tsconfig: si falta en uno, compila pero el editor no
    // resuelve (o al revés).
    alias: {
      "@": path.resolve(__dirname, "./src"),
      // `npm run dev:mock`: la UI en un navegador normal, con un backend de
      // mentira (src/mock). Solo se activa con VITE_MOCK=1; el build de Tauri no
      // lo ve nunca.
      ...(process.env.VITE_MOCK
        ? {
            "@tauri-apps/api/core": path.resolve(__dirname, "./src/mock/tauri-core.ts"),
            "@tauri-apps/api/event": path.resolve(__dirname, "./src/mock/tauri-event.ts"),
          }
        : {}),
    },
  },
  server: {
    port: 5173,
    strictPort: true,
  },
  build: {
    outDir: "dist",
  },
  test: {
    environment: "jsdom",
    setupFiles: ["./src/test/setup.ts"],
    css: false,
  },
});
