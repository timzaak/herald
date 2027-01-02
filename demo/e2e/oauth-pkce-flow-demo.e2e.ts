// OAuth PKCE happy-path demos: full code+PKCE flow, normal login regression,
// login-page state, and MCP browser authorization via the built-in herald-mcp client.

import { test, expect, cleanupTestData } from './fixtures/demo-page.fixtures'
import { waitForRealmSessionPersisted } from './helpers/realm-session'
import {
  BASE_URL,
  MCP_CLIENT_ID,
  MCP_LOOPBACK_REDIRECT_URI,
  generatePKCEPair,
  mcpAuthorize,
  mcpResourceUri,
  oauthAuthorize,
  oauthTokenExchange,
  seedOAuthClientApp,
  completeOAuthLoginAndGetAuthCode,
  completeConsentLoginAndGetRedirect,
  blockExternalCallback,
  isLoginApiResponse,
} from './helpers/oauth-helpers'
import { verifyTestEnvironment } from './helpers/environment-setup'
import { DEMO_ADMIN, createBearerApiContext } from './helpers/auth'
import * as crypto from 'node:crypto'

test.describe('[OAuth PKCE] Happy Path Demo Tests', () => {
  let testStartTime: number

  test.beforeEach(async ({ page, testStartTime: startTime }) => {
    testStartTime = startTime

    await verifyTestEnvironment(page, {
      requiredRealms: ['admin'],
      requiredUsers: ['admin@cas.com'],
    })
  })

  test.afterEach(async ({ page }) => {
    await cleanupTestData(page, DEMO_ADMIN.realmId, {
      timestamp: testStartTime,
    })
  })

  test('Full OAuth Authorization Code + PKCE Flow', async ({ page, loginPage }) => {
    const realmId = DEMO_ADMIN.realmId
    const redirectUri = 'https://example.com/oauth/callback'
    const state = crypto.randomUUID()

    let clientId: string

    await test.step('Given: Admin is logged in', async () => {
      await loginPage.loginAsAdmin(DEMO_ADMIN.email, DEMO_ADMIN.password, realmId)
    })

    await test.step('And: OAuth client app is seeded', async () => {
      const adminApiContext = await createBearerApiContext(loginPage.getAccessToken())
      const result = await seedOAuthClientApp(adminApiContext, realmId, {
        appName: `PKCE Flow Test ${Date.now()}`,
        redirectUris: [redirectUri],
      })
      clientId = result.clientId
    })

    const pkce = generatePKCEPair()
    expect(pkce.code_verifier).toHaveLength(43)
    expect(pkce.code_challenge).toBeTruthy()

    let redirectLocation: string

    await test.step('When: Third-party SPA calls authorize endpoint', async () => {
      const result = await oauthAuthorize(BASE_URL, realmId, {
        client_id: clientId,
        redirect_uri: redirectUri,
        state,
        code_challenge: pkce.code_challenge,
      })

      expect(result.status).toBe(302)
      expect(result.redirectLocation).toBeTruthy()
      redirectLocation = result.redirectLocation!

      expect(redirectLocation).toContain(`/${realmId}/auth/consent`)
      expect(redirectLocation).toContain('oauthClientId=')
      expect(redirectLocation).toContain('redirectUri=')
      expect(redirectLocation).toContain('state=')
    })

    let authCode: string

    await test.step('And: User follows redirect to login page', async () => {
      // Clear cookies + storage so the browser appears unauthenticated (a leftover
      // Bearer-model session redirects to the dashboard)
      await page.context().clearCookies()
      await page.evaluate(() => {
        localStorage.clear()
        sessionStorage.clear()
      })
      await page.goto(`${BASE_URL}${redirectLocation}`, { waitUntil: 'domcontentloaded' })
      await expect(page.getByTestId('login-card')).toBeVisible({ timeout: 10000 })
      await expect(page.getByTestId('email-input')).toBeVisible()
      await expect(page.getByTestId('password-input')).toBeVisible()
      await expect(page.getByTestId('login-submit-button')).toBeVisible()
    })

    await test.step('And: User submits credentials', async () => {
      // Block navigation to the unreachable callback URL
      await blockExternalCallback(page)

      // Capture the login response at the network level: the redirect navigation destroys
      // the Playwright response context
      let capturedLoginBody: { redirectTo: string } | undefined
      await page.route('**/api/auth/*/login', async (route) => {
        const response = await route.fetch()
        const body = await response.text()
        try { capturedLoginBody = JSON.parse(body) } catch { /* not JSON */ }
        await route.fulfill({ response, body })
      })

      await page.getByTestId('email-input').fill(DEMO_ADMIN.email)
      await page.getByTestId('password-input').fill(DEMO_ADMIN.password)
      await page.getByTestId('login-submit-button').click()

      await page.waitForResponse(isLoginApiResponse, { timeout: 15000 })
      expect(capturedLoginBody).toBeTruthy()

      const redirectTo: string = capturedLoginBody!.redirectTo

      // Deferred consent: a fresh client's login redirectTo is the consent page URL, not
      // the code callback — complete the consent leg (probe → approve → decision) to reach
      // the final callback URL. A remembered grant skips straight to the code.
      const finalRedirect = new URL(redirectTo).searchParams.get('code')
        ? redirectTo
        : await completeConsentLoginAndGetRedirect(page, redirectTo)

      expect(finalRedirect).toContain(redirectUri)
      expect(finalRedirect).toContain('code=')
      expect(finalRedirect).toContain(`state=${state}`)

      authCode = new URL(finalRedirect).searchParams.get('code')!
      expect(authCode).toBeTruthy()
      expect(authCode).toMatch(/^ac_/)
    })

    await test.step('Then: Third-party backend exchanges code for token', async () => {
      const tokenResult = await oauthTokenExchange(BASE_URL, realmId, {
        grant_type: 'authorization_code',
        code: authCode!,
        redirect_uri: redirectUri,
        client_id: clientId,
        code_verifier: pkce.code_verifier,
      })

      expect('access_token' in tokenResult).toBe(true)
      const tokenResponse = tokenResult as { access_token: string; token_type: string; expires_in: number }
      expect(tokenResponse.access_token).toBeTruthy()
      expect(tokenResponse.token_type).toBe('Bearer')
      expect(tokenResponse.expires_in).toBeGreaterThan(0)
    })
  })

  test('Normal Login Regression', async ({ page, loginPage }) => {
    const realmId = DEMO_ADMIN.realmId

    await test.step('Given: User navigates to login page', async () => {
      await page.goto(`${BASE_URL}/${realmId}/auth/login`, { waitUntil: 'domcontentloaded' })
      await expect(page.getByTestId('login-card')).toBeVisible({ timeout: 10000 })
    })

    await test.step('When: User submits credentials without OAuth params', async () => {
      const loginResponsePromise = page.waitForResponse(isLoginApiResponse, { timeout: 15000 })
      await page.getByTestId('email-input').fill(DEMO_ADMIN.email)
      await page.getByTestId('password-input').fill(DEMO_ADMIN.password)
      await page.getByTestId('login-submit-button').click()
      const loginResponse = await loginResponsePromise
      expect(loginResponse.ok()).toBe(true)
    })

    await test.step('Then: Login succeeds and redirects to dashboard', async () => {
      await page.waitForURL(new RegExp(`/${realmId}(/|$|\\?)`), { timeout: 15000 })
      expect(page.url()).toMatch(new RegExp(`/${realmId}(/|$|\\?)`))
    })

    await test.step('And: Bearer token is persisted in localStorage', async () => {
      // Client switch rotates the token family but keeps the same per-realm slot —
      // the persisted proof of the completed PKCE exchange (see helpers/realm-session.ts)
      await waitForRealmSessionPersisted(page, realmId)
    })
  })

  test('OAuth Login Page State Verification', async ({ page }) => {
    const realmId = DEMO_ADMIN.realmId
    const fakeOAuthClientId = 'test-oauth-client'
    const fakeRedirectUri = 'https://example.com/callback'
    const fakeState = crypto.randomUUID()

    await test.step('When: User navigates with full OAuth params', async () => {
      const url = `${BASE_URL}/${realmId}/auth/login?oauthClientId=${encodeURIComponent(fakeOAuthClientId)}&redirectUri=${encodeURIComponent(fakeRedirectUri)}&state=${encodeURIComponent(fakeState)}`
      await page.goto(url, { waitUntil: 'domcontentloaded' })
    })

    await test.step('Then: Login form is visible and submit button is enabled', async () => {
      await expect(page.getByTestId('login-card')).toBeVisible({ timeout: 10000 })
      await expect(page.getByTestId('login-form')).toBeVisible()
      await expect(page.getByTestId('email-input')).toBeVisible()
      await expect(page.getByTestId('password-input')).toBeVisible()

      const submitButton = page.getByTestId('login-submit-button')
      await expect(submitButton).toBeVisible()
      // Submit button should NOT be disabled when OAuth params are complete
      await expect(submitButton).toBeEnabled()
    })

    await test.step('When: User navigates with partial OAuth params (only oauthClientId)', async () => {
      const url = `${BASE_URL}/${realmId}/auth/login?oauthClientId=${encodeURIComponent(fakeOAuthClientId)}`
      await page.goto(url, { waitUntil: 'domcontentloaded' })
    })

    await test.step('Then: OAuth incomplete error is visible', async () => {
      await expect(page.getByTestId('oauth-incomplete-error')).toBeVisible({ timeout: 10000 })
    })

    await test.step('And: Submit button is disabled', async () => {
      const submitButton = page.getByTestId('login-submit-button')
      await expect(submitButton).toBeVisible()
      await expect(submitButton).toBeDisabled()
    })
  })

  test('MCP Browser Authorization via Built-in herald-mcp Client', async ({ page }) => {
    const realmId = DEMO_ADMIN.realmId
    const redirectUri = MCP_LOOPBACK_REDIRECT_URI
    const resource = mcpResourceUri(BASE_URL, realmId)

    let abandonedLoginUrl: string

    await test.step('When: An MCP authorize URL opens a pending browser session', async () => {
      const result = await mcpAuthorize(realmId, { resource })

      expect(result.status).toBe(302)
      expect(result.redirectLocation).toBeTruthy()
      expect(result.redirectLocation).toContain(`/${realmId}/auth/consent`)
      abandonedLoginUrl = result.redirectLocation!
    })

    await test.step('And: Abandoning before login yields no code and blocks nothing', async () => {
      // Abandonment leaves no residue: a brand-new authorize works immediately.
      // Stay on the app origin — about:blank makes WebStorage unreachable for the login helper.
      await page.context().clearCookies()
      await page.goto(`${BASE_URL}${abandonedLoginUrl}`, { waitUntil: 'domcontentloaded' })
      await expect(page.getByTestId('login-card')).toBeVisible({ timeout: 10000 })

      const fresh = await mcpAuthorize(realmId, { resource })
      expect(fresh.status).toBe(302)
      expect(fresh.redirectLocation).toContain(`/${realmId}/auth/consent`)
    })

    let authCode: string
    let pkce: ReturnType<typeof generatePKCEPair>

    await test.step('When: A fresh full MCP authorization completes in the browser', async () => {
      const flowResult = await completeOAuthLoginAndGetAuthCode(
        page,
        BASE_URL,
        realmId,
        MCP_CLIENT_ID,
        redirectUri,
        crypto.randomUUID(),
        { email: DEMO_ADMIN.email, password: DEMO_ADMIN.password },
        { resource }
      )
      authCode = flowResult.authCode
      pkce = flowResult.pkce
      expect(authCode).toMatch(/^ac_/)
    })

    await test.step('Then: The PKCE code exchanges for an MCP access token', async () => {
      const tokenResult = await oauthTokenExchange(BASE_URL, realmId, {
        grant_type: 'authorization_code',
        code: authCode!,
        redirect_uri: redirectUri,
        client_id: MCP_CLIENT_ID,
        code_verifier: pkce.code_verifier,
        // The code's resource binding is mandatory on the exchange too (backend/api-oauth/src/token.rs)
        resource,
      })

      // Public client: PKCE alone (no secret); the token is bound to the MCP resource (DEC-mcp-server-003)
      expect('access_token' in tokenResult).toBe(true)
      const tokenResponse = tokenResult as {
        access_token: string
        token_type: string
        expires_in: number
      }
      expect(tokenResponse.access_token).toBeTruthy()
      expect(tokenResponse.token_type).toBe('Bearer')
      expect(tokenResponse.expires_in).toBeGreaterThan(0)
    })
  })
})
