/** Sustituto de `@tauri-apps/api/event` para `npm run dev:mock` (ver tauri-core.ts). */
export type UnlistenFn = () => void;

type Handler = (ev: { payload: unknown }) => void;
const handlers = new Map<string, Set<Handler>>();

export async function listen<T>(
  topic: string,
  handler: (ev: { payload: T }) => void
): Promise<UnlistenFn> {
  const set = handlers.get(topic) ?? new Set();
  set.add(handler as Handler);
  handlers.set(topic, set);
  return () => set.delete(handler as Handler);
}

export function emit(topic: string, payload: unknown) {
  handlers.get(topic)?.forEach((h) => h({ payload }));
}
