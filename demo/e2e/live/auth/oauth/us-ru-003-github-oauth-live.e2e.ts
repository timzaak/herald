// Live GitHub OAuth success smoke (US-RU-003 Scenario 2 only; manual-assisted).
// Requires real GitHub OAuth app credentials in demo/.env.demo and HEADED=1; skips otherwise.
// Callback URL must be http://localhost:8080/api/oauth/{realmId}/github/callback and backend public_base_url must
// match (use scripts/ngrok-tunnel.py for remote hosts). The test pauses on the GitHub login page — complete
// CAPTCHA/2FA/consent manually within 2 minutes and it auto-continues.

import { test, expect } from '../../../fixtures/demo-auth.fixtures'
import { secrets, hasGitHubOAuth } from '../../../secrets/env'
import { seedOAuthConfig } from '../../../secrets/realm-seed'
import { createAdminApiContext, logout } from '../../../helpers/auth'
import { realmRefreshTokenKey } from '../../../helpers/realm-session'

const BASE_URL = process.env.BASE_URL || 'http://localhost:3000'
const REALM_ID = 'admin'

test.describe('[Live][Auth OAuth] US-RU-003: GitHub OAuth login', () => {
  test.beforeEach(async ({ page, demoLogger }) => {
    test.skip(!hasGitHubOAuth(), 'GitHub OAuth credentials not configured in .env.demo')
    test.skip(!process.env.HEADED, 'Live OAuth tests require headed mode (set HEADED=1)')

    // /api/oauth-configs requires a Bearer Authorization header; page.request
    // (cookies only) returns 401 "missing bearer token".
    await test.step('Setup: seed GitHub OAuth config', async () => {
      const api = await createAdminApiContext(page, demoLogger, REALM_ID)
      await seedOAuthConfig(api, REALM_ID, {
        providerType: 'github',
        clientId: secrets.github.clientId!,
        clientSecret: secrets.github.clientSecret!,
        scopes: ['user:email'],
        enabled: true,
      })
      demoLogger.testCode.log('[Live] ✓ GitHub OAuth config seeded')

      // Logout so the OAuth flow starts from the login page
      await logout(page)
    })
  })

  test.afterEach(async ({ page, demoLogger }) => {
    // Cleanup: delete the GitHub OAuth config
    try {
      const api = await createAdminApiContext(page, demoLogger, REALM_ID)
      const response = await api.delete(
        `${BASE_URL}/api/oauth-configs/github`,
      )
      if (response.ok()) {
        demoLogger.testCode.log('[Live] ✓ GitHub OAuth config deleted')
      } else {
        demoLogger.testCode.log(`[Live] ✗ GitHub OAuth config delete returned ${response.status()}`)
      }
    } catch (error) {
      demoLogger.testCode.log(`[Live] ✗ failed to clean up GitHub OAuth config: ${error}`)
      console.error('[cleanup] Failed to clean up GitHub OAuth config:', error)
    }
  })

  test('US-RU-003 Scenario 2: GitHub login succeeds with manual authorization', async ({ page, demoLogger }) => {
    test.setTimeout(180_000)

    // Step 2: Navigate to login page and verify GitHub button exists
    await test.step('Given the login page with GitHub OAuth enabled', async () => {
      await page.goto(`${BASE_URL}/${REALM_ID}/auth/login`, {
        waitUntil: 'domcontentloaded',
      })
      await page.waitForLoadState('networkidle')

      const githubButton = page.getByTestId('oauth-login-button-github')
      await expect(githubButton).toBeVisible({ timeout: 10000 })
      demoLogger.testCode.log('[Live] ✓ GitHub OAuth button is visible on login page')
    })

    // Step 3: Accept OAuth consent, click GitHub button, validate redirect URL, then pause for manual login
    await test.step('When clicking GitHub OAuth button and authorizing on GitHub', async () => {
      const oauthConsentCheckbox = page.getByTestId('oauth-consent-checkbox')
      await expect(oauthConsentCheckbox).toBeVisible({ timeout: 5000 })
      await oauthConsentCheckbox.click()

      const githubButton = page.getByTestId('oauth-login-button-github')
      await githubButton.click()

      // Wait for the redirect to GitHub (frontend does window.location.href)
      await page.waitForURL('**github.com/**', { timeout: 15_000 })

      // The redirect URL goes to GitHub. If not logged in, GitHub redirects to
      // github.com/login?...&return_to=<encoded /login/oauth/authorize URL>.
      // Extract the actual OAuth URL from return_to if present, or use current URL directly.
      const currentUrl = page.url()
      const urlObj = new URL(currentUrl)
      let authUrl = currentUrl

      if (urlObj.searchParams.has('return_to')) {
        // GitHub login redirect — the real OAuth URL is encoded in return_to
        const returnTo = urlObj.searchParams.get('return_to')!
        authUrl = returnTo.startsWith('http')
          ? decodeURIComponent(returnTo)
          : `https://github.com${decodeURIComponent(returnTo)}`
      }

      const authUrlObj = new URL(authUrl)
      const stateToken = authUrlObj.searchParams.get('state') ?? ''

      // Validate the auth URL structure
      expect(authUrl).toContain('github.com/login/oauth/authorize')
      expect(authUrlObj.searchParams.get('client_id')).toBe(secrets.github.clientId)
      expect(authUrlObj.searchParams.get('state')).toBe(stateToken)
      expect(authUrlObj.searchParams.get('scope')).toContain('user:email')
      console.log(`[step-3] Auth URL validated: ${authUrl}`)
      console.log(`[step-3] Redirected to: ${currentUrl}`)

      // >>> MANUAL INTERVENTION REQUIRED <<<
      // The test pauses here. In the opened browser window:
      //   1. Log in to GitHub (handle CAPTCHA / 2FA if prompted)
      //   2. Click "Authorize" on the consent screen
      //   3. The test will automatically continue after the callback
      console.log('')
      console.log('========================================')
      console.log('  PLEASE COMPLETE GITHUB LOGIN')
      console.log('  in the browser window...')
      console.log('========================================')
      console.log('')
    })

    // Step 4: Wait for the OAuth callback to complete and verify the result
    await test.step('Then the OAuth callback succeeds and user is logged in', async () => {
      // Wait for navigation away from GitHub, through the backend OAuth callback
      // and /callback PKCE exchange, to the authenticated realm page
      await page.waitForURL(
        (url) => {
          const href = url.toString()
          return (
            !href.includes('github.com') &&
            !href.includes('/api/oauth/') &&
            !url.pathname.startsWith('/callback')
          )
        },
        { timeout: 120_000 }, // 2 minutes for manual login + /callback PKCE exchange
      )

      const currentUrl = page.url()
      console.log(`[step-4] Callback completed, current URL: ${currentUrl}`)

      // Verify we're back on our app and authenticated
      // The frontend should redirect to an authenticated page after successful OAuth
      expect(currentUrl).toContain(REALM_ID)
      expect(currentUrl).not.toContain('/auth/login')

      // Verify we have auth cookies / tokens
      const cookies = await page.context().cookies()
      const hasAuthCookie = cookies.some(
        (c) => c.name === 'X-Auth' || c.name === 'auth_token' || c.name === 'token',
      )

      if (hasAuthCookie) {
        demoLogger.testCode.log('[Live] ✓ Auth cookie found - OAuth login successful')
      } else {
        // Check localStorage as fallback (Herald SDK persists per-realm refresh
        // token under the canonical realm-session slot; see helpers/realm-session)
        const refreshTokenKey = realmRefreshTokenKey(REALM_ID)
        const hasLocalToken = await page.evaluate((key) => {
          return !!(
            localStorage.getItem(key) ||
            localStorage.getItem('auth_token') ||
            localStorage.getItem('token') ||
            localStorage.getItem('accessToken')
          )
        }, refreshTokenKey)
        expect(hasLocalToken).toBeTruthy()
        demoLogger.testCode.log('[Live] ✓ Auth token in localStorage - OAuth login successful')
      }

      demoLogger.testCode.log('[Live] ✓ Full GitHub OAuth flow completed successfully')
    })
  })
})
