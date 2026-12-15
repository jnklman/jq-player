// How the page reaches the backend: `invoke` for commands, `listen` for events. The page's WebSocket (`socket.ts`)
// is put in place with `useTransport` before anything is sent (tests put the fake backend there). `api.ts` goes
// through here only.

export type UnlistenFn = () => void;

export interface Transport {
  invoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T>;
  /** Calls `handler` with the payload of every `event` until the returned function is called. */
  listen<T>(event: string, handler: (payload: T) => void): Promise<UnlistenFn>;
  /** Tells the backend that the page still holds a soundboard button down. */
  holding(): void;
}

let current: Transport | null = null;

/** Sends commands and takes events through `transport` from now on; call it before the store starts. */
export function useTransport(transport: Transport) {
  current = transport;
}

function transport(): Transport {
  if (!current) throw new Error('no transport: call useTransport first');
  return current;
}

export function invoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return transport().invoke<T>(cmd, args);
  } catch (e) {
    return Promise.reject(e);
  }
}

export function holding() {
  current?.holding();
}

export function listen<T>(event: string, handler: (payload: T) => void): Promise<UnlistenFn> {
  try {
    return transport().listen<T>(event, handler);
  } catch (e) {
    return Promise.reject(e);
  }
}
