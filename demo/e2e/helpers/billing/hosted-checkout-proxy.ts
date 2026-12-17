/**
 * Optional browser proxy for tests that reach provider-hosted checkouts
 * (creem.io, checkout.stripe.com).
 *
 * The hosted checkout can be unreachable directly from some networks while a
 * local proxy (e.g. Clash on 127.0.0.1:7890) reaches it fine. Set
 * DEMO_BROWSER_PROXY in demo/.env.demo to route the calling file's browser
 * through it; localhost always bypasses the proxy so the local frontend is
 * never affected. Left unset, the browser connects directly as before.
 *
 * Call once at the top level of the test file (before any `test.describe`),
 * passing that file's `test` object — `test.use` only applies to tests of the
 * same instance.
 */

/** Structural subset of Playwright's test object that `test.use` needs. */
type ProxyCapableTest = {
  use: (fixtures: { proxy: { server: string; bypass: string } }) => void
}

export function applyHostedCheckoutBrowserProxy(test: ProxyCapableTest): void {
  const browserProxy = process.env.DEMO_BROWSER_PROXY
  if (browserProxy) {
    test.use({ proxy: { server: browserProxy, bypass: 'localhost,127.0.0.1' } })
  }
}

/**
 * Context options carrying the same proxy, for MANUALLY created browser
 * contexts (`browser.newContext(...)`) — the `test.use` route above only
 * covers fixture-provided contexts, so a file driving the hosted checkout on
 * a hand-rolled context must spread these into its newContext call.
 */
export function hostedCheckoutProxyContextOptions(): {
  proxy?: { server: string; bypass: string }
} {
  const browserProxy = process.env.DEMO_BROWSER_PROXY
  return browserProxy
    ? { proxy: { server: browserProxy, bypass: 'localhost,127.0.0.1' } }
    : {}
}
