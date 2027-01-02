// One call provisions a wechat purchase demo realm: local WeChat Pay v3 mock (wechat-pay-mock.ts), generated key
// material, and realm_config rows via seedWechatConfig (base_url -> mock; platform_public_key override).

import type { APIRequestContext, Page } from '@playwright/test'
import type { LoginPage } from '../../pages/login-page'
import { createBearerApiContext, REALM_ADMINS } from '../auth'
import { seedWechatConfig } from '../../secrets/realm-seed'
import { startWechatPayMock, type WechatPayMock } from './wechat-pay-mock'
import { generateWechatDemoKeyMaterial, type WechatDemoKeyMaterial } from './wechat-webhook-simulation'

// Dedicated permission-free purchaser: sibling specs grant the shared seed
// user roles whose manage visibility flips its post-login landing
// (redirectPathForPermissions) — this account keeps the wechat specs
// order-independent. Get-or-create, idempotent across runs.
const DEMO_USER_EMAIL = 'wechat-jsapi-user@realm-001.com'
const DEMO_USER_PASSWORD = 'password'

// Seeded by demo_seed.py _ensure_wechat_pay_demo_data. priceId doubles as the purchase-price-card testid suffix;
// amounts are provider_product_info price in fen and must equal the forged callback amount.total.
export const WECHAT_DEMO = {
  PRICE_ID: 'demo-wechat-pay-points-price',
  AMOUNT_FEN: 1000,
  MEMBERSHIP_PRICE_ID: 'demo-wechat-pay-membership-30d',
  MEMBERSHIP_AMOUNT_FEN: 2000,
} as const

export interface WechatPayDemoEnv {
  mock: WechatPayMock
  material: WechatDemoKeyMaterial
  demoUser: { email: string; password: string }
}

export async function setupWechatPayRealm(
  page: Page,
  loginPage: LoginPage,
  realmId: string,
): Promise<WechatPayDemoEnv> {
  const mock = await startWechatPayMock()
  const material = generateWechatDemoKeyMaterial()

  const admin = REALM_ADMINS[realmId]
  if (!admin) {
    throw new Error(`[wechat-demo-setup] no seeded admin credentials for realm "${realmId}"`)
  }
  await loginPage.loginAsAdmin(admin.email, admin.password, realmId)
  const apiContext = await createBearerApiContext(loginPage.getAccessToken())
  let provisioned = false
  try {
    await ensureDemoUser(apiContext)
    await seedWechatConfig(apiContext, realmId, {
      appId: 'wx-demo-appid-001',
      mchId: '1900000109',
      privateKeyPem: material.merchantPrivateKeyPem,
      serialNo: 'DEMO-MCH-SERIAL-0001',
      apiV3Key: material.apiV3Key,
      notifyUrl: `https://demo.invalid/api/third/pay/${realmId}/wechat/webhooks`,
      platformPublicKeyPem: material.platform.publicKeyPem,
      baseUrl: mock.url,
    })
    provisioned = true
  } finally {
    // A failed run must not leak the API context nor leave the mock's port
    // bound; the specs keep the mock only after successful provisioning.
    await apiContext.dispose()
    if (!provisioned) await mock.close()
  }

  return { mock, material, demoUser: { email: DEMO_USER_EMAIL, password: DEMO_USER_PASSWORD } }
}

async function ensureDemoUser(api: APIRequestContext): Promise<void> {
  const baseUrl = process.env.BASE_URL || 'http://localhost:3000'
  // The email filter is partial-match and the list is paged: only an exact
  // hit may skip creation — a same-page partial match is another account.
  for (let pageIndex = 0; ; pageIndex++) {
    const listed = await api.get(
      `${baseUrl}/api/users?email=${encodeURIComponent(DEMO_USER_EMAIL)}&page=${pageIndex}&pageSize=50`,
    )
    if (!listed.ok()) {
      throw new Error(
        `[wechat-demo-setup] demo user lookup failed: ${listed.status()} ${await listed.text().catch(() => '')}`,
      )
    }
    const body = (await listed.json()) as
      | Array<{ email?: string }>
      | { items?: Array<{ email?: string }>; data?: Array<{ email?: string }>; users?: Array<{ email?: string }> }
    const rows = Array.isArray(body) ? body : (body.items ?? body.data ?? body.users ?? [])
    if (rows.some((row) => row.email === DEMO_USER_EMAIL)) return
    if (rows.length === 0) break
  }

  const created = await api.post(`${baseUrl}/api/users`, {
    data: { email: DEMO_USER_EMAIL, password: DEMO_USER_PASSWORD, roleIds: [] },
  })
  if (!created.ok()) {
    throw new Error(
      `[wechat-demo-setup] demo user creation failed: ${created.status()} ${await created.text().catch(() => '')}`,
    )
  }
}
