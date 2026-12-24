import { Page, Locator, expect, type Response } from '@playwright/test'
import { SELECTORS } from '../selectors'
import { BasePage } from './base-page'
import { dismissOnboardingWelcomeDialogIfPresent } from '../helpers/onboarding-dismiss'
import { waitForRealmSessionPersisted } from '../helpers/realm-session'
import type { UnifiedLogger } from 'playwright-unified-logger'

export interface LoginCredentials {
  email: string
  password: string
}

export class LoginPage extends BasePage {
  private accessToken: string | null = null

  readonly container: Locator
  readonly title: Locator
  readonly emailInput: Locator
  readonly passwordInput: Locator
  readonly submitButton: Locator
  readonly errorMessage: Locator

  constructor(page: Page, logger?: UnifiedLogger) {
    super(page, logger)
    this.container = page.locator(SELECTORS.login.container)
    this.title = page.locator(SELECTORS.login.title)
    this.emailInput = page.locator(SELECTORS.login.emailInput)
    this.passwordInput = page.locator(SELECTORS.login.passwordInput)
    this.submitButton = page.locator(SELECTORS.login.submitButton)
    this.errorMessage = page.locator(SELECTORS.login.errorMessage)
  }

  async goto(realmId: string = 'admin', clientId?: string): Promise<void> {
    let url = `/${realmId}/auth/login`
    if (clientId) {
      url += `?clientId=${encodeURIComponent(clientId)}`
    }
    const BASE_URL = process.env.BASE_URL || 'http://localhost:3000'
    await this.page.goto(`${BASE_URL}${url}`, { waitUntil: 'domcontentloaded' })

    // Wait a moment for the page to fully load and process any redirects
    await this.page.waitForTimeout(500)

    const currentUrl = this.page.url()
    console.log(`[LoginPage] Current URL: ${currentUrl}`)

    // Admin console and user account center live at TOP-LEVEL paths with no realm
    // prefix (/manage, /user/profile); realm-scoped variants kept for backward-compat.
    const BASE_URL_NO_SLASH = BASE_URL.replace(/\/$/, '')
    const isRedirectedToDashboard = currentUrl.includes(`/${realmId}/manage`)
      || currentUrl.startsWith(`${BASE_URL_NO_SLASH}/manage`)
    const isRedirectedToProfile = currentUrl.includes(`/${realmId}/user/profile`)
      || currentUrl.startsWith(`${BASE_URL_NO_SLASH}/user/profile`)
      || currentUrl.startsWith(`${BASE_URL_NO_SLASH}/user`)
    const isRedirectedToRealm = currentUrl.match(new RegExp(`/${realmId}/?(\\?.*)?$`)) !== null

    console.log(`[LoginPage] Dashboard: ${isRedirectedToDashboard}, Profile: ${isRedirectedToProfile}, Realm: ${isRedirectedToRealm}`)

    if (isRedirectedToDashboard || isRedirectedToProfile || isRedirectedToRealm) {
      console.log(`[LoginPage] Already logged in, redirected to: ${currentUrl}`)
      return
    }

    await expect(this.container).toBeVisible()
  }

  async waitForReady(): Promise<void> {
    await expect(this.container).toBeVisible()
    await expect(this.title).toBeVisible()
    await expect(this.emailInput).toBeVisible()
    await expect(this.passwordInput).toBeVisible()
    await expect(this.submitButton).toBeVisible()
  }

  async fillLoginForm(credentials: LoginCredentials): Promise<void> {
    await this.fillField(this.emailInput, credentials.email)
    await this.fillField(this.passwordInput, credentials.password)
  }

  async submit(): Promise<void> {
    await this.smartClick(this.submitButton)
    // Note: Don't wait for networkidle here - it's handled in login() method
  }

  // Bearer sessions persist in localStorage `auth-storage` (not cookies); a leftover store
  // keeps the root loader redirecting away from auth pages, so clear + reload unconditionally —
  // the loader's redirect is async and a URL reading /auth/login can still redirect a tick later.
  private async forceFreshLoginPage(realmId: string = 'admin'): Promise<void> {
    const beforeUrl = this.page.url()
    console.log(`[LoginPage] Forcing fresh login page for realm ${realmId} (was on: ${beforeUrl})`)

    try {
      await this.page.evaluate(() => {
        localStorage.clear()
        sessionStorage.clear()
      })
    } catch {
      // page not on an http origin yet — ignore; the goto below lands on origin
    }

    const BASE_URL = process.env.BASE_URL || 'http://localhost:3000'
    await this.page.goto(`${BASE_URL}/${realmId}/auth/login`, {
      waitUntil: 'load',
    })

    // A raced rehydrate can still pull the URL off /auth/login; settle, else re-navigate once
    await this.page.waitForURL(/\/auth\/login/, { timeout: 10000 }).catch(() => {})
    const onLoginUrl = /\/auth\/login/.test(this.page.url())
    const cardVisible = await this.container
      .isVisible({ timeout: 3000 })
      .catch(() => false)
    if (!onLoginUrl || !cardVisible) {
      await this.page.goto(`${BASE_URL}/${realmId}/auth/login`, {
        waitUntil: 'load',
      })
      await this.page.waitForURL(/\/auth\/login/, { timeout: 10000 }).catch(() => {})
    }
    await expect(this.container).toBeVisible()
  }

  async login(credentials: LoginCredentials): Promise<Response | null> {
    await this.fillLoginForm(credentials)

    const loginResponsePromise = this.page.waitForResponse(
      response =>
        /^\/api\/auth\/[^/]+\/login$/.test(new URL(response.url()).pathname)
        && response.request().method() === 'POST',
      { timeout: 10000 }
    ).catch(() => null)
    await this.submit()
    const loginResponse = await loginResponsePromise

    if (loginResponse && !loginResponse.ok()) {
      const errorBody = await loginResponse.text().catch(() => 'Unable to read error body')
      console.error(`[LoginPage] Login API failed: ${loginResponse.status()} - ${errorBody}`)
      throw new Error(`Login failed: API returned ${loginResponse.status()}`)
    }

    if (loginResponse) {
      console.log(`[LoginPage] Login API response status: ${loginResponse.status()}`)
    }

    // Login-time legal re-consent: without accepting, the user stays on /auth/login
    // and downstream profile assertions fail (mirrors helpers/auth.ts).
    const reconsentView = this.page.locator(SELECTORS.legalConsent.loginReconsentView)
    const needsReconsent = await reconsentView.isVisible({ timeout: 3000 }).catch(() => false)
    if (needsReconsent) {
      console.log(`[LoginPage] Login-time re-consent required; agreeing to current agreements`)
      const agreeButton = this.page.locator(SELECTORS.legalConsent.loginAgreeAndContinueButton)
      await this.smartClick(agreeButton)
    }

    return loginResponse
  }

  // Fresh login: always clears cookies first to avoid stale auth state
  async loginAsAdmin(
    email: string = 'admin@cas.com',
    password: string = 'password',
    realmId: string = 'admin'
  ): Promise<string> {
    this.accessToken = null
    // localStorage is cleared per-test by the test's beforeEach on the app origin, so do NOT
    // blanket-clear here — it would log out a fixture-established session, forcing a re-login.
    await this.page.context().clearCookies()
    console.log(`[LoginPage] Cookies cleared for fresh authentication`)

    console.log(`[LoginPage] Logging in as ${email} to realm ${realmId}`)

    await this.goto(realmId)

    // Skip re-login when the existing session already matches; force a fresh page
    // only if the login card did not render (e.g. stale session redirected us away).
    const onLoginCard = await this.container.isVisible({ timeout: 1000 }).catch(() => false)
    if (!onLoginCard) {
      const sessionUser = await this.page
        .evaluate(() => {
          try {
            const raw = window.localStorage.getItem('auth-storage')
            if (!raw) return null
            const parsed = JSON.parse(raw)
            return parsed?.state?.user?.email ?? null
          } catch {
            return null
          }
        })
        .catch(() => null)

      if (sessionUser === email) {
        console.log(`[LoginPage] Already logged in as ${email}; skipping re-login`)
        return ''
      }

      await this.forceFreshLoginPage(realmId)
    }

    const tokenResponsePromise = this.page.waitForResponse(
      response =>
        new URL(response.url()).pathname === `/api/oauth/${realmId}/token`
        && response.request().method() === 'POST',
      { timeout: 10000 }
    ).catch(() => null)

    const switchResponsePromise = this.page.waitForResponse(
      response =>
        new URL(response.url()).pathname === '/api/auth/browser-token/switch-client'
        && response.request().method() === 'POST',
      { timeout: 15000 },
    ).catch(() => null)

    const loginResponse = await this.login({ email, password })

    if (!loginResponse) {
      throw new Error('[LoginPage] Login API response was not captured')
    }
    if (!loginResponse.ok()) {
      const errorBody = await loginResponse.text().catch(() => 'Unable to read error body')
      console.error(`[LoginPage] Login API failed: ${loginResponse.status()} - ${errorBody}`)
      throw new Error(`Login failed: API returned ${loginResponse.status()}`)
    }

    const loginData = await loginResponse.json()
    const userId = loginData.userId
    const hasDirectAdminToken =
      typeof loginData.accessToken === 'string'
      && loginData.clientId === 'admin-web-console'
    let accessToken = typeof loginData.accessToken === 'string' ? loginData.accessToken : null
    if (!accessToken) {
      const tokenResponse = await tokenResponsePromise
      if (!tokenResponse) {
        throw new Error('[LoginPage] OAuth token response was not captured')
      }
      if (!tokenResponse.ok()) {
        const errorBody = await tokenResponse.text().catch(() => 'Unable to read error body')
        throw new Error(`PKCE token exchange failed: API returned ${tokenResponse.status()} ${errorBody}`)
      }
      const tokenData = await tokenResponse.json()
      accessToken = typeof tokenData.access_token === 'string' ? tokenData.access_token : null
    }

    await this.page.waitForURL(
      url => url.pathname === `/${realmId}/manage` || url.pathname.startsWith(`/${realmId}/manage/`),
      { timeout: 15000 },
    )

    if (!hasDirectAdminToken) {
      const switchResponse = await switchResponsePromise
      if (!switchResponse) {
        throw new Error('[LoginPage] Admin client switch response was not captured')
      }
      if (!switchResponse.ok()) {
        const errorBody = await switchResponse.text().catch(() => 'Unable to read error body')
        throw new Error(`Admin client switch failed: API returned ${switchResponse.status()} ${errorBody}`)
      }
      const switchData = await switchResponse.json()
      if (switchData.clientId !== 'admin-web-console') {
        throw new Error(`Admin client switch returned unexpected clientId: ${switchData.clientId}`)
      }
      if (typeof switchData.accessToken !== 'string' || !switchData.accessToken) {
        throw new Error('Admin client switch response did not include an accessToken')
      }
      accessToken = switchData.accessToken
    }

    if (!accessToken) {
      throw new Error('[LoginPage] Login completed without an access token')
    }
    this.accessToken = accessToken
    console.log(`[LoginPage] Login successful, userId: ${userId}`)

    await waitForRealmSessionPersisted(this.page, realmId)

    await expect(this.page).toHaveURL(/\/manage(?:\/|\?|$)/)

    // Fresh browser contexts lack the onboarding marker, so the welcome dialog mounts and
    // intercepts clicks until dismissed; demos keeping the dialog use dismissOnboarding: false.
    await dismissOnboardingWelcomeDialogIfPresent(this.page)

    return userId
  }

  getAccessToken(): string {
    if (!this.accessToken) {
      throw new Error('[LoginPage] Access token unavailable; a fresh login is required')
    }
    return this.accessToken
  }

  // Regular users land on user-facing routes (profile/points), not admin console routes
  async loginAsUser(
    email: string,
    password: string,
    realmId: string,
    clientId?: string
  ): Promise<void> {
    this.accessToken = null
    await this.page.context().clearCookies()
    console.log(`[LoginPage] Cookies cleared for fresh user authentication`)

    console.log(`[LoginPage] Logging in as user ${email} to realm ${realmId}`)

    await this.goto(realmId, clientId)

    const onLoginCard = await this.container.isVisible({ timeout: 1000 }).catch(() => false)
    if (!onLoginCard) {
      await this.forceFreshLoginPage(realmId)
    }

    const tokenResponsePromise = this.page.waitForResponse(
      response =>
        new URL(response.url()).pathname === `/api/oauth/${realmId}/token`
        && response.request().method() === 'POST',
      { timeout: 10000 },
    ).catch(() => null)

    // Frontend always runs the client-switch gate on login: switching creates a NEW first-party
    // token family and REVOKES the source, so the captured OAuth token is revoked and
    // getAccessToken() must return the post-switch token (mirrors loginAsAdmin).
    const switchResponsePromise = this.page.waitForResponse(
      response =>
        new URL(response.url()).pathname === '/api/auth/browser-token/switch-client'
        && response.request().method() === 'POST',
      { timeout: 15000 },
    ).catch(() => null)

    const loginResponse = await this.login({ email, password })
    if (!loginResponse) {
      throw new Error('[LoginPage] Login API response was not captured')
    }
    if (!loginResponse.ok()) {
      const errorBody = await loginResponse.text().catch(() => 'Unable to read error body')
      throw new Error(`Login failed: API returned ${loginResponse.status()} ${errorBody}`)
    }

    const loginData = await loginResponse.json()
    let accessToken = typeof loginData.accessToken === 'string' ? loginData.accessToken : null
    if (!accessToken) {
      const tokenResponse = await tokenResponsePromise
      if (!tokenResponse) {
        throw new Error('[LoginPage] OAuth token response was not captured')
      }
      if (!tokenResponse.ok()) {
        const errorBody = await tokenResponse.text().catch(() => 'Unable to read error body')
        throw new Error(`PKCE token exchange failed: API returned ${tokenResponse.status()} ${errorBody}`)
      }
      const tokenData = await tokenResponse.json()
      accessToken = typeof tokenData.access_token === 'string' ? tokenData.access_token : null
    }

    if (!accessToken) {
      throw new Error('[LoginPage] Login completed without an access token')
    }

    await this.page.waitForURL(
      new RegExp(`^http://localhost:3000/(user|${realmId})(/|\\?|$)`),
      { timeout: 15000 }
    )

    // Tolerate a missing switch — the gate is conditional on clientId mismatch
    const switchResponse = await switchResponsePromise
    if (switchResponse) {
      if (!switchResponse.ok()) {
        const errorBody = await switchResponse.text().catch(() => 'Unable to read error body')
        console.warn(`[LoginPage] User client switch failed (keeping source token): ${switchResponse.status()} - ${errorBody}`)
      } else {
        const switchData = await switchResponse.json().catch(() => null)
        const switchToken = typeof switchData?.accessToken === 'string' ? switchData.accessToken : null
        if (switchToken) {
          console.log(`[LoginPage] User client switch succeeded; using post-switch access token`)
          accessToken = switchToken
        } else {
          console.warn(`[LoginPage] User client switch response did not include an accessToken; keeping source token`)
        }
      }
    } else {
      console.log(`[LoginPage] No user client switch response captured; keeping source access token`)
    }

    this.accessToken = accessToken

    await waitForRealmSessionPersisted(this.page, realmId)
  }

  async getErrorMessage(): Promise<string> {
    const visible = await this.isVisible(this.errorMessage)
    if (!visible) return ''
    return await this.getText(this.errorMessage)
  }

  async hasError(): Promise<boolean> {
    return await this.isVisible(this.errorMessage)
  }

  async isOnLoginPage(): Promise<boolean> {
    const url = this.getUrl()
    return url.includes('/login') && await this.isVisible(this.container)
  }
}
