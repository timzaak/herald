// Post-auth-rewrite the access token is in-memory only; the persisted session artifact is the SDK refresh token
// under herald.refreshToken:{realmId} (one slot per realm). It lands/clears asynchronously — poll, never sample once.

import { expect, type Page } from '@playwright/test'

/** localStorage slot holding the realm's persisted refresh token. */
export function realmRefreshTokenKey(realmId: string): string {
  return `herald.refreshToken:${realmId}`
}

/** Poll until the realm's refresh-token slot holds a token (login completed). */
export async function waitForRealmSessionPersisted(page: Page, realmId: string): Promise<void> {
  await expect
    .poll(() =>
      page.evaluate((key) => Boolean(localStorage.getItem(key)), realmRefreshTokenKey(realmId)),
    )
    .toBe(true)
}

/** Poll until the realm's refresh-token slot is empty (logout completed). */
export async function waitForRealmSessionCleared(page: Page, realmId: string): Promise<void> {
  await expect
    .poll(() =>
      page.evaluate((key) => localStorage.getItem(key) === null, realmRefreshTokenKey(realmId)),
    )
    .toBe(true)
}
