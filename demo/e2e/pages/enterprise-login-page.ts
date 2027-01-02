import { checkEnterprisePanel } from './enterprise-accessibility'
import { randomUUID } from 'node:crypto'
import { expect, type APIRequestContext } from '@playwright/test'
import { generatePKCEPair, oauthAuthorize, oauthTokenExchange } from '../helpers/oauth-helpers'
import { BASE_URL } from '../helpers/environment-setup'
import { SELECTORS } from '../selectors'
import { BACKEND_BASE_URL } from '../helpers/ext-api-helper'
import { BasePage } from './base-page'

export class EnterpriseLoginPage extends BasePage {
  async startOnCustomDomain(
    org: { id: string; clientId: string; api: APIRequestContext },
    redirectUri: string,
  ) {
    const config = BASE_URL + '/api/realms/admin/config/custom-domain'
    const current = await org.api.get(config)
    expect(current.ok()).toBe(true)
    const previous = (await current.json()).published.hostname
    const hostname = previous || 'login.esi.test'
    if (!previous) expect((await org.api.put(config, { data: { hostname } })).ok()).toBe(true)
    try {
      // Keep the mirror origin separate. Only the Host lookup needs the original
      // hostname because Vite rewrites Host on its API proxy.
      const mirror = 'http://127.0.0.1:3000'
      const path = '/api/public-config/custom-domain/resolve'
      await this.page.route(mirror + path, async (route) => {
        const response = await this.page.request.get(BACKEND_BASE_URL + path, {
          headers: { Host: hostname },
        })
        await route.fulfill({ response })
      })
      return await this.start(org, redirectUri, mirror)
    } finally {
      if (!previous) expect((await org.api.put(config, { data: { hostname: null } })).ok()).toBe(true)
    }
  }

  async start(org: { id: string; clientId: string }, redirectUri: string, mirror?: string) {
    const pkce = generatePKCEPair()
    const params = {
      scope: 'openid',
      client_id: org.clientId,
      redirect_uri: redirectUri,
      state: randomUUID(),
    }
    const auth = await oauthAuthorize(BASE_URL, 'admin', { ...params, code_challenge: pkce.code_challenge })
    expect(auth.status, auth.errorBody).toBe(302)
    const login = new URL(auth.redirectLocation!, BASE_URL)
    login.pathname = '/admin/auth/login'
    login.searchParams.set('orgId', org.id)
    await this.page.route(redirectUri + '?**', (route) => route.fulfill({ body: 'OAuth callback' }))
    if (mirror) {
      const metadata = this.page.waitForResponse(mirror + '/api/auth/saml/admin/' + org.id + '/metadata')
      await this.goto(mirror + '/auth/login' + login.search)
      expect((await metadata).ok()).toBe(true)
      await expect(this.page).toHaveURL((url) => url.origin === BASE_URL && url.pathname === login.pathname)
    } else await this.goto(login.href)
    const heading = this.page.getByRole('heading', { name: 'North', exact: true })
    await expect(heading).toBeInViewport()
    await checkEnterprisePanel(this.page, 'login')
    return async () => {
      // Deferred OAuth consent: a first-time login stops on the consent page
      // for manual approval; a remembered grant visits it but auto-approves.
      const landedOnConsent = await this.page
        .waitForURL(
          (url) => url.href.startsWith(redirectUri + '?') || url.pathname.includes('/auth/consent'),
          { timeout: 15000 },
        )
        .then(() => this.page.url().includes('/auth/consent'))
        .catch(() => false)
      if (landedOnConsent) {
        // Click only when manual approval is really pending: the card wrapper
        // renders for remembered grants too, and their auto-approve keeps the
        // authorize button disabled until the callback navigation completes.
        const authorizeButton = this.page.locator(SELECTORS.oauthConsent.authorizeButton)
        const needsApproval = await authorizeButton
          .waitFor({ state: 'visible', timeout: 3000 })
          .then(() =>
            expect
              .poll(
                // URL first: isEnabled() throws when the button is gone from
                // the navigated-away callback page.
                async () =>
                  this.page.url().includes('code=') || (await authorizeButton.isEnabled()),
                { timeout: 5000 },
              )
              .toBe(true),
          )
          .then(() => !this.page.url().includes('code='))
          .catch(() => false)
        if (needsApproval) {
          await authorizeButton.click()
        }
      }
      await expect(this.page).toHaveURL((url) => url.href.startsWith(redirectUri + '?'), {
        timeout: 15000,
      })
      const result = new URL(this.page.url()).searchParams
      expect(result.get('state')).toBe(params.state)
      const token = await oauthTokenExchange(BASE_URL, 'admin', {
        client_id: org.clientId,
        redirect_uri: redirectUri,
        grant_type: 'authorization_code',
        code: result.get('code')!,
        code_verifier: pkce.code_verifier,
      })
      if (!('access_token' in token)) throw new Error(token.error)
      const subject = async () => {
        const info = await this.page.request.get(BASE_URL + '/api/oauth/admin/userinfo', {
          headers: { Authorization: 'Bearer ' + token.access_token },
        })
        expect(info.status()).toBe(200)
        const { sub } = await info.json()
        expect(sub).toBeTruthy()
        return sub as string
      }
      const userId = await subject()
      return { userId, subject }
    }
  }

  async directoryLogin(username: string, password: string) {
    await this.page.getByLabel('Corporate username').fill(username)
    const field = this.page.getByLabel('Corporate password', { exact: true })
    await field.fill(password)
    await field.press('Enter')
  }

  async authenticate() {
    const saml = this.page.getByRole('button', { name: /Continue with your enterprise account/ })
    await expect(saml).toBeInViewport()
    await this.page.keyboard.press('Tab')
    await expect(saml).toBeFocused()
    const response = this.page.waitForResponse((r) => new URL(r.url()).pathname === '/sso')
    await this.page.keyboard.press('Enter')
    const result = await response
    if (!result.ok()) throw new Error(await result.text())
    await this.page.getByRole('button', { name: 'Authenticate employee' }).click()
  }

  async secondFactor(code: () => string) {
    const field = this.page.getByLabel('Verification Code', { exact: true })
    await expect(field).toBeFocused()
    await checkEnterprisePanel(this.page, 'mfa')
    await expect(this.page).not.toHaveURL(/orgChallenge|org_challenge|tempToken/)
    await field.fill(code())
  }

  async backupCode(code: string) {
    await checkEnterprisePanel(this.page, 'mfa')
    await this.page.getByRole('button', { name: 'Use a backup code instead' }).click()
    await this.page.getByLabel('Backup Code', { exact: true }).fill(code)
  }

  async link(email: string, password: string) {
    const field = this.page.getByLabel('Email address', { exact: true })
    await expect(field).toBeVisible()
    await checkEnterprisePanel(this.page, 'challenge')
    await expect(this.page).not.toHaveURL(/orgChallenge|org_challenge/)
    await field.fill(email)
    await field.press('Enter')
    await this.proveAccount(password)
  }

  async proveAccount(password: string) {
    const original = this.page.getByLabel('Password', { exact: true })
    await expect(original).toBeVisible()
    // The challenge form re-renders while its pending-status query settles; a
    // keystroke into the pre-settle input is lost with the replaced DOM. Drain
    // the query round-trips before interacting with the form.
    await this.page.waitForLoadState('networkidle')
    await original.fill('not-the-password')
    await original.press('Enter')
    await expect(this.page.getByRole('alert')).toContainText('Verification failed')
    await expect(original).toHaveAttribute('aria-invalid', 'true')
    await expect(original).toHaveAccessibleDescription(/Verification failed/)
    await original.fill(password)
    await original.press('Enter')
  }
}
