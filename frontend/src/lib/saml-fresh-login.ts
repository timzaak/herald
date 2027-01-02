// Only the transaction probe can request a fresh login. A crafted redirect
// alone must never exempt an authenticated visitor from the login guard.
let pending: { realmId: string; redirect: string; expires: number } | undefined

export function requestFreshLogin(realmId: string, txId: string) {
  pending = { realmId, redirect: '/auth/saml-continue?tx=' + txId, expires: Date.now() + 300000 }
}
export function matchesFreshLogin(realmId: string, path: string, redirect: string | null) {
  if (
    !pending ||
    pending.realmId !== realmId ||
    pending.expires <= Date.now() ||
    path !== '/auth/login' ||
    pending.redirect !== redirect
  ) {
    pending = undefined
    return false
  }
  return true
}
