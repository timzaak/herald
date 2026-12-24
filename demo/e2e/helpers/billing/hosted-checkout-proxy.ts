// Optional browser proxy for provider-hosted checkouts: set DEMO_BROWSER_PROXY in demo/.env.demo (localhost
// always bypasses). Call once at top level with the file's test object — test.use applies per test instance.
type ProxyCapableTest = {
  use: (fixtures: { proxy: { server: string; bypass: string } }) => void
}

export function applyHostedCheckoutBrowserProxy(test: ProxyCapableTest): void {
  const browserProxy = process.env.DEMO_BROWSER_PROXY
  if (browserProxy) {
    test.use({ proxy: { server: browserProxy, bypass: 'localhost,127.0.0.1' } })
  }
}

// test.use only covers fixture-provided contexts; spread these into newContext for hand-rolled contexts.
export function hostedCheckoutProxyContextOptions(): {
  proxy?: { server: string; bypass: string }
} {
  const browserProxy = process.env.DEMO_BROWSER_PROXY
  return browserProxy
    ? { proxy: { server: browserProxy, bypass: 'localhost,127.0.0.1' } }
    : {}
}
