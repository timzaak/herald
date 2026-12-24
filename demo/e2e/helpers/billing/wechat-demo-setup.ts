// One call provisions a wechat purchase demo realm: local WeChat Pay v3 mock (wechat-pay-mock.ts), generated key
// material, and realm_config rows via seedWechatConfig (base_url -> mock; platform_public_key override).

import type { Page } from '@playwright/test'
import type { LoginPage } from '../../pages/login-page'
import { createBearerApiContext, REALM_ADMINS } from '../auth'
import { seedWechatConfig } from '../../secrets/realm-seed'
import { startWechatPayMock, type WechatPayMock } from './wechat-pay-mock'
import { generateWechatDemoKeyMaterial, type WechatDemoKeyMaterial } from './wechat-webhook-simulation'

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
  await apiContext.dispose()

  return { mock, material }
}
