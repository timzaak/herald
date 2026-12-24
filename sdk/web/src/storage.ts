/**
 * Pluggable refresh-token storage (DEC-js-sdk-006). The access token never
 * passes through here — it lives only in the in-memory holder. Default persists
 * the rotating refresh token to `localStorage`; SSR integrators inject an adapter.
 */

import { HeraldError } from './errors'

export interface TokenStorage {
  getRefreshToken(): string | null
  setRefreshToken(token: string | null): void
  /**
   * Identity of the shared storage slot, used as the cross-tab refresh-lock
   * key (`navigator.locks`); absent → per-instance single-flight only, and
   * concurrent tabs sharing the slot can trigger the backend's reuse detection.
   */
  readonly scopeKey?: string
}

/** In-memory storage: nothing survives a page reload. */
export function memoryStorage(): TokenStorage {
  let token: string | null = null
  return {
    getRefreshToken: () => token,
    setRefreshToken: (t) => {
      token = t
    },
  }
}

/**
 * `localStorage`-backed storage (browser default). Throws `HeraldError
 * { kind: 'ssr-no-storage' }` when `localStorage` is unavailable (SSR/Node).
 */
export function localStorageStorage(key: string): TokenStorage {
  if (typeof localStorage === 'undefined' || localStorage === null) {
    throw new HeraldError({
      kind: 'ssr-no-storage',
      message:
        'localStorage is unavailable in this environment. Inject a TokenStorage adapter via `storage`, or use memoryStorage().',
    })
  }
  return {
    // The slot key doubles as the cross-tab refresh-lock identity.
    scopeKey: key,
    getRefreshToken: () => localStorage.getItem(key),
    setRefreshToken: (t) => {
      if (t === null) {
        localStorage.removeItem(key)
      } else {
        localStorage.setItem(key, t)
      }
    },
  }
}
