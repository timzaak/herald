
import { Page, expect, request, type APIRequestContext, type Response } from '@playwright/test'
import { SELECTORS } from '../selectors'
import { LoginPage } from '../pages/login-page'
import { dismissOnboardingWelcomeDialogIfPresent } from './onboarding-dismiss'
import type { UnifiedLogger } from 'playwright-unified-logger'

const BASE_URL = process.env.BASE_URL || 'http://localhost:3000'


export const DEMO_ADMIN = {
  email: 'admin@cas.com',
  password: 'password',
  realmId: 'admin',
}

// Missing entries fall back to DEMO_ADMIN (admin@cas.com), which fails for other realms — add each demo realm here.
export const REALM_ADMINS: Record<string, { email: string; password: string }> = {
  admin: { email: 'admin@cas.com', password: 'password' },
  realm1: { email: 'realm1-admin@test.com', password: 'password' },
  realm2: { email: 'realm2-admin@test.com', password: 'password' },
  'realm-001': { email: 'admin@realm-001.com', password: 'password' },
}

export const DEMO_USERS = {
  user1: {
    email: 'user1@demo.com',
    password: 'password123',
    realmId: 'admin',
  },
  user2: {
    email: 'user2@demo.com',
    password: 'password123',
    realmId: 'admin',
  },
}

export async function createBearerApiContext(accessToken: string): Promise<APIRequestContext> {
  if (!accessToken) {
    throw new Error('Cannot create an authenticated API context without an access token')
  }

  return request.newContext({
    extraHTTPHeaders: {
      Authorization: `Bearer ${accessToken}`,
    },
  })
}

export async function createAdminApiContext(
  page: Page,
  demoLogger: UnifiedLogger,
  realmId: string
): Promise<APIRequestContext> {
  const credentials = REALM_ADMINS[realmId]
  if (!credentials) {
    throw new Error(`[Auth] No admin credentials registered for realm "${realmId}"`)
  }

  demoLogger.testCode.log(`[Auth] Logging in as admin of realm "${realmId}"...`)
  const loginPage = new LoginPage(page, demoLogger)
  await loginPage.loginAsAdmin(credentials.email, credentials.password, realmId)

  return createBearerApiContext(loginPage.getAccessToken())
}


function isAdminConsoleUrl(url: string): boolean {
  try {
    return /\/manage(\/|$)/.test(new URL(url).pathname)
  } catch {
    return false
  }
}

export async function loginWithCredentials(
  page: Page,
  options: {
    realmId: string
    email: string
    password: string
    waitNavigation?: boolean
    dismissOnboarding?: boolean
  }
): Promise<void> {
  const { realmId, email, password, waitNavigation = true, dismissOnboarding = true } = options

  console.log(`[Auth] 使用凭证登录到 realm: ${realmId} (email: ${email})`)

  await clearSessionData(page)

  await page.goto(`${BASE_URL}/${realmId}/auth/login`, { waitUntil: 'domcontentloaded' })

  if (isAuthenticatedRealmUrl(page.url(), realmId)) {
    console.log(`[Auth] 用户已登录到 realm ${realmId}，跳过登录步骤`)
    return
  }

  await page.waitForSelector('[data-testid="email-input"]', { timeout: 10000 })
  await page.waitForSelector('[data-testid="password-input"]', { timeout: 10000 })
  await page.fill('[data-testid="email-input"]', email)
  await page.fill('[data-testid="password-input"]', password)
  await page.waitForSelector('[data-testid="login-submit-button"]', { timeout: 5000 })
  await page.click('[data-testid="login-submit-button"]')

  const loginResponse = await waitForLoginResponse(page)
  if (loginResponse && !loginResponse.ok()) {
    const errorBody = await loginResponse.text().catch(() => 'Unable to read error body')
    console.error(`[Auth] Login API failed: ${loginResponse.status()} - ${errorBody}`)
    throw new Error(`Login failed: API returned ${loginResponse.status()}`)
  }

  await acceptLoginReconsentIfPresent(page, realmId)

  if (waitNavigation) {
    await verifyPostLoginNavigation(page, { expectedRoute: 'dashboard', realmId })
  }

  // 首登引导只挂载在管理控制台（/manage 树）；普通用户落在 /user，无需处理
  if (dismissOnboarding && isAdminConsoleUrl(page.url())) {
    await dismissOnboardingWelcomeDialogIfPresent(page)
  }

  console.log(`[Auth] 登录成功`)
}

export async function loginAsAdmin(
  page: Page,
  options: {
    realmId?: string
    waitNavigation?: boolean
    forceRelogin?: boolean
    totpCode?: string
    getToken?: boolean
    dismissOnboarding?: boolean
  } = {}
): Promise<void | string> {
  const { realmId = 'admin', waitNavigation = true, forceRelogin = false, totpCode, getToken = false, dismissOnboarding = true } = options

  console.log(`[Auth] 使用管理员账号登录到 realm: ${realmId}`)

  const credentials = REALM_ADMINS[realmId] || DEMO_ADMIN
  console.log(`[Auth] 使用凭证: ${credentials.email} (realm: ${realmId})`)

  let shouldRelogin = forceRelogin

  if (!shouldRelogin) {
    const cookies = await page.context().cookies()
    const xAuthCookie = cookies.find(c => c.name === 'X-Auth')

    if (xAuthCookie && xAuthCookie.value) {
      const cookieEmail = xAuthCookie.value.split('_')[0]
      if (cookieEmail !== credentials.email) {
        console.log(`[Auth] 当前 session 用户与目标用户不匹配，重新登录`)
        shouldRelogin = true
      }
    }
  }

  // Recognize both top-level /manage and legacy /{realmId}/manage as the admin console.
  const currentUrl = page.url()
  const isOnTargetRealmDashboard = currentUrl.includes(`/${realmId}/manage`)
    || isAdminConsoleUrl(currentUrl)

  if (!shouldRelogin && isOnTargetRealmDashboard) {
    console.log(`[Auth] 用户已登录到 realm ${realmId}，跳过登录步骤`)
    return
  }

  if (shouldRelogin || !isOnTargetRealmDashboard) {
    await clearSessionData(page)
  }

  await page.goto(`${BASE_URL}/${realmId}/auth/login`, { waitUntil: 'domcontentloaded' })

  const postGotoUrl = page.url()
  const postGotoPath = (() => { try { return new URL(postGotoUrl).pathname } catch { return postGotoUrl } })()
  if (postGotoUrl.includes(`/${realmId}/manage`)
      || postGotoPath.startsWith('/manage')
      || postGotoPath.startsWith('/user')
      || postGotoUrl === `${BASE_URL}/${realmId}`) {
    console.log(`[Auth] 用户已登录到 realm ${realmId}，跳过登录步骤`)
    return
  }

  await page.waitForSelector('[data-testid="email-input"]', { timeout: 10000 })
  await page.waitForSelector('[data-testid="password-input"]', { timeout: 10000 })
  await page.fill('[data-testid="email-input"]', credentials.email)
  await page.fill('[data-testid="password-input"]', credentials.password)
  await page.waitForSelector('[data-testid="login-submit-button"]', { timeout: 5000 })
  await page.click('[data-testid="login-submit-button"]')

  const loginResponse = await waitForLoginResponse(page)
  if (loginResponse && !loginResponse.ok()) {
    const errorBody = await loginResponse.text().catch(() => 'Unable to read error body')
    console.error(`[Auth] Login API failed: ${loginResponse.status()} - ${errorBody}`)
    throw new Error(`Login failed: API returned ${loginResponse.status()}`)
  }

  await acceptLoginReconsentIfPresent(page, realmId)

  const totpInput = page.getByTestId('totp-verification-code-input')
  const requiresTOTP = await totpInput.isVisible({ timeout: 2000 }).catch(() => false)

  if (requiresTOTP) {
    console.log(`[Auth] 登录需要 TOTP 验证`)

    if (!totpCode) {
      throw new Error(
        'Login requires TOTP verification but no TOTP code was provided. ' +
        'Please provide the totpCode parameter to loginAsAdmin().'
      )
    }

    console.log(`[Auth] 输入 TOTP 验证码`)
    await expect(totpInput).toBeVisible()
    await totpInput.fill(totpCode)

    // TOTP 表单输入 6 位数字后自动提交.
    console.log(`[Auth] 等待 TOTP 验证完成`)
  }

  if (waitNavigation) {
    await verifyPostLoginNavigation(page, { expectedRoute: 'dashboard', realmId })
  }

  // 管理员必然落在管理控制台：默认关闭首登引导欢迎弹窗保证控制台步骤无遮挡（引导类 demo 用 dismissOnboarding: false 保留）
  if (dismissOnboarding && isAdminConsoleUrl(page.url())) {
    await dismissOnboardingWelcomeDialogIfPresent(page)
  }

  console.log(`[Auth] 登录成功`)

  if (getToken) {
    const token = await extractAuthToken(page)
    if (token) {
      console.log(`[Auth] 成功提取 auth token`)
      return token
    } else {
      console.warn(`[Auth] 未能提取 auth token`)
    }
  }
}

export async function logout(page: Page): Promise<void> {
  console.log('[Auth] 执行登出操作')

  try {
    const userAvatar = page.locator('[data-testid="user-avatar"]').first()
    if (await userAvatar.isVisible({ timeout: 2000 })) {
      await userAvatar.click()

      const logoutMenuItem = page.locator('[data-testid="logout-menu-item"]').first()
      if (await logoutMenuItem.isVisible({ timeout: 2000 })) {
        await logoutMenuItem.click()
        await page.waitForURL('**/login', { timeout: 5000 })
        console.log('[Auth] UI 登出成功')
      }
    }
  } catch (error) {
    console.log('[Auth] 登出过程出错，尝试直接清除会话数据')
  } finally {
    await clearSessionData(page)

    // domcontentloaded is a more stable readiness signal than networkidle: persistent connections (query refetch
        // intervals, websockets) keep the network busy and aborted whole test files in beforeEach.
    await page.goto(`${BASE_URL}/admin/auth/login`, { waitUntil: 'domcontentloaded' })
    console.log('[Auth] 已清除所有会话数据')
  }
}


// Exported so admin-setup helpers can leave a clean unauthenticated state: otherwise the next goto to an auth
// page is bounced to /manage by the root loader and the login card never renders.
export async function clearSessionData(page: Page): Promise<void> {
  await page.context().clearCookies()
  try {
    await page.evaluate(() => {
      localStorage.clear()
      sessionStorage.clear()
    })
  } catch {
    // localStorage 访问被阻止，忽略错误
  }
}

async function extractAuthToken(page: Page): Promise<string | null> {
  try {
    const localToken = await page.evaluate(() => {
      return localStorage.getItem('auth_token') ||
             localStorage.getItem('token') ||
             localStorage.getItem('accessToken')
    })
    if (localToken) {
      console.log(`[Auth] 从 localStorage 提取 token`)
      return localToken
    }

    const cookies = await page.context().cookies()
    const authCookie = cookies.find(c =>
      c.name === 'auth_token' ||
      c.name === 'token' ||
      c.name === 'X-Auth' ||
      c.name === 'session'
    )
    if (authCookie && authCookie.value) {
      console.log(`[Auth] 从 cookie 提取 token: ${authCookie.name}`)
      return authCookie.value
    }

    const sessionToken = await page.evaluate(() => {
      return sessionStorage.getItem('auth_token') ||
             sessionStorage.getItem('token')
    })
    if (sessionToken) {
      console.log(`[Auth] 从 sessionStorage 提取 token`)
      return sessionToken
    }

    console.warn(`[Auth] 未能从任何来源提取 token`)
    return null
  } catch (error) {
    console.error(`[Auth] 提取 token 时出错:`, error)
    return null
  }
}

async function waitForLoginResponse(page: Page): Promise<Response | null> {
  const loginPromise = page
    .waitForResponse(
      response => response.url().includes('/login') && response.request().method() === 'POST',
      { timeout: 10000 }
    )
    .catch(() => null)

  const loginResponse = await loginPromise
  if (loginResponse) {
    console.log(`[Auth] 登录 API 响应状态: ${loginResponse.status()}`)
  }

  return loginResponse
}

async function acceptLoginReconsentIfPresent(page: Page, realmId: string): Promise<void> {
  const reconsentView = page.locator(SELECTORS.legalConsent.loginReconsentView)
  const needsReconsent = await reconsentView.isVisible({ timeout: 3000 }).catch(() => false)

  if (!needsReconsent) {
    return
  }

  console.log('[Auth] Login-time re-consent required; agreeing to current agreements')
  const agreeButton = page.locator(SELECTORS.legalConsent.loginAgreeAndContinueButton)
  await Promise.all([
    page.waitForURL((url) => !url.pathname.endsWith(`/${realmId}/auth/login`), {
      timeout: 15000,
    }),
    agreeButton.click(),
  ])
}

async function verifyPostLoginNavigation(
  page: Page,
  config: { expectedRoute: string; realmId: string; timeout?: number }
): Promise<void> {
  const { expectedRoute, realmId, timeout = 10000 } = config

  console.log(`[Auth] Verifying navigation to ${expectedRoute}...`)

  try {
    await page.waitForURL(
      (url) => {
        const path = url.pathname
        return path.startsWith(`/${realmId}/manage`)
          || path.startsWith(`/${realmId}/user`)
          || path.startsWith('/manage')
          || path.startsWith('/user/profile')
          || path.startsWith('/user')
          || path === `/${realmId}`
          || path.startsWith(`/${realmId}/${expectedRoute}`)
      },
      { timeout }
    )
  } catch {
    const currentUrl = page.url()
    console.log(`[Auth] Current URL after timeout: ${currentUrl}`)

    if (currentUrl.includes(`/${realmId}/`) || currentUrl === `/${realmId}`) {
      console.log('[Auth] URL matches realm root, continuing...')
    } else if (currentUrl.includes('/login')) {
      throw new Error(`Login failed: Still on login page`)
    }
  }

  if (expectedRoute === 'dashboard') {
    const currentUrl = page.url()
    console.log(`[Auth] Current URL: ${currentUrl}`)

    if (!isAuthenticatedRealmUrl(currentUrl, realmId)) {
      throw new Error(`Expected to be on an authenticated realm page, but URL is: ${currentUrl}`)
    }

    try {
      await page.waitForLoadState('domcontentloaded', { timeout: 3000 })
    } catch {
      console.log('[Auth] domcontentloaded timeout, but URL is correct, continuing...')
    }

    console.log('[Auth] Dashboard navigation verified')
  }
}

function isAuthenticatedRealmUrl(currentUrl: string, realmId: string): boolean {
  const normalizedBaseUrl = BASE_URL.replace(/\/$/, '')
  const rootUrl = `${normalizedBaseUrl}/${realmId}`
  const allowedPrefixes = [
    `${rootUrl}/manage`,
    `${rootUrl}/user`,
    `${rootUrl}/profile`,
  ]

  if (currentUrl === rootUrl) {
    return true
  }

  if (allowedPrefixes.some(prefix => currentUrl.startsWith(prefix))) {
    return true
  }

  // Session-scoped bare paths (/manage, /user) are legal post-login landing pages (custom-domain dual-mode routing).
    // See frontend/src/lib/realm-routing.ts realmPath() and DEFAULT_ADMIN_REDIRECT.
  const sessionScopedPrefixes = [
    `${normalizedBaseUrl}/manage`,
    `${normalizedBaseUrl}/user`,
  ]
  return sessionScopedPrefixes.some(prefix => currentUrl.startsWith(prefix))
}
