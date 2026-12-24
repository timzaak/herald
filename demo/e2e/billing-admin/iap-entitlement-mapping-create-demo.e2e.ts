// US-IAP-002

import { test, cleanupTestData, expect } from '../fixtures/demo-page.fixtures'
import { verifyTestEnvironment } from '../helpers/environment-setup'
import { loginAsAdmin, DEMO_ADMIN } from '../helpers/auth'
import { PaymentProvidersPage } from '../pages/payment-providers-page'
import { EntitlementMappingsPage } from '../pages/entitlement-mappings-page'
import { CREDIT_BUCKET_NAMES } from '../helpers/billing/bucket-seed-ids'
import { SELECTORS } from '../selectors'

const SEED_BUCKET_NAME = CREDIT_BUCKET_NAMES.PRIMARY_POOL

test.describe('[Billing Admin] IAP entitlement mapping 创建 (US-IAP-002)', () => {
  let testStartTime: number
  let mappingsPage: EntitlementMappingsPage

  test.beforeAll(async () => {
    // Throwaway context keeps the per-test admin login clean; configureIapProvider is idempotent (edit branch re-saves).
    const { chromium } = await import('@playwright/test')
    const browser = await chromium.launch()
    const context = await browser.newContext()
    const page = await context.newPage()
    try {
      await loginAsAdmin(page, { realmId: DEMO_ADMIN.realmId })
      const providersPage = new PaymentProvidersPage(page)

      // Production-shaped credentials; no live App Store API calls on the management path.
      await providersPage.goto(DEMO_ADMIN.realmId)
      await providersPage.configureIapProvider('apple', {
        bundleId: 'com.cas.iap.demo',
        issuerId: 'iap-apple-issuer-demo',
        keyId: 'IAPDEMOKEY1',
        privateKeyP8: [
          '-----BEGIN PRIVATE KEY-----',
          'MIGTAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBHkwdwIBAQQgiapdemoiapdemoiapdem',
          'Pa5eiTcXkDTUkJiumGmfvNq-1h8WodLJvL3ObG02Il2CgYIKoZIzj0DAQehRANCAAS',
          '-----END PRIVATE KEY-----',
        ].join('\n'),
        environment: 'production',
      })

      await providersPage.goto(DEMO_ADMIN.realmId)
      await providersPage.configureIapProvider('google', {
        packageName: 'com.cas.iap.demo',
        serviceAccountJson: JSON.stringify({
          type: 'service_account',
          project_id: 'cas-iap-demo',
          private_key_id: 'iapgooglekeydemo',
          private_key:
            '-----BEGIN PRIVATE KEY-----\nMIIBdemo\n-----END PRIVATE KEY-----\n',
          client_email: 'iap-demo@cas-iap-demo.iam.gserviceaccount.com',
          client_id: 'iap-demo-client',
          auth_uri: 'https://accounts.google.com/o/oauth2/auth',
          token_uri: 'https://oauth2.googleapis.com/token',
        }),
      })
    } finally {
      await context.close()
      await browser.close()
    }
  })

  test.beforeEach(async ({ page, demoLogger }) => {
    testStartTime = Date.now()
    await verifyTestEnvironment(page, {
      requiredRealms: [DEMO_ADMIN.realmId],
      requiredUsers: [DEMO_ADMIN.email],
    })
    await loginAsAdmin(page, { realmId: DEMO_ADMIN.realmId })
    mappingsPage = new EntitlementMappingsPage(page, demoLogger)
    await mappingsPage.goto(DEMO_ADMIN.realmId)
    await mappingsPage.waitForDataLoaded()
    await demoLogger.testCode.log('On entitlement-mappings page (admin persona)')
  })

  test.afterEach(async ({ page, demoLogger }) => {
    await cleanupTestData(page, DEMO_ADMIN.realmId, {
      keepUsers: [DEMO_ADMIN.email],
      timestamp: testStartTime,
    })
    await demoLogger.testCode.log('Test data cleaned up')
  })

  test('[US-IAP-002 S1] recurring IAP mapping (Apple App Store)', async ({
    page,
    demoLogger,
  }) => {
    const runId = Date.now()
    const externalProductId = `com.example.pro.monthly.${runId}`
    const entitlementKey = `iap-pro-${runId}`

    await test.step('When: fill create-mapping form (recurring apple)', async () => {
      await mappingsPage.fillCreateMappingForm({
        provider: 'apple',
        externalProductId,
        entitlementKey,
        bucketName: SEED_BUCKET_NAME,
        billingType: 'recurring',
        billingPeriod: 'monthly',
        pointRuleTriggers: ['subscription_initial', 'subscription_renewal'],
        pointsAmount: 100,
      })
      await demoLogger.testCode.log('Create-mapping form filled (recurring apple)')
    })

    await test.step('Then: submit returns to the list', async () => {
      await mappingsPage.submitCreateMapping()
      await mappingsPage.expectCreateMappingFormClosed()
      await demoLogger.testCode.log('Create-mapping page left after submit')
    })

    await test.step('Then: new product row appears in the mapping list', async () => {
      // Persistent-state assertion on the list, NOT a toast (list refreshes via ['entitlement-mappings'] invalidation).
      const row = page.locator(
        SELECTORS.multiPriceMapping.mappingProductRow(externalProductId),
      )
      await expect(row).toBeVisible({ timeout: 15000 })
      await demoLogger.testCode.log(
        `New mapping product row visible: ${externalProductId}`,
      )
    })
  })

  test('[US-IAP-002 S2] one_time IAP mapping (Google Play)', async ({
    page,
    demoLogger,
  }) => {
    const runId = Date.now()
    const externalProductId = `com.example.pack.${runId}`
    const entitlementKey = `iap-pack-${runId}`

    await test.step('When: fill create-mapping form (one_time google)', async () => {
      await mappingsPage.fillCreateMappingForm({
        provider: 'google',
        externalProductId,
        entitlementKey,
        bucketName: SEED_BUCKET_NAME,
        billingType: 'one_time',
        pointRuleTriggers: ['topup'],
        pointsAmount: 1000,
        validityDays: 30,
      })
      await demoLogger.testCode.log('Create-mapping form filled (one_time google)')
    })

    await test.step('Then: submit returns to the list', async () => {
      await mappingsPage.submitCreateMapping()
      await mappingsPage.expectCreateMappingFormClosed()
      await demoLogger.testCode.log('Create-mapping page left after submit')
    })

    await test.step('Then: new product row appears in the mapping list', async () => {
      const row = page.locator(
        SELECTORS.multiPriceMapping.mappingProductRow(externalProductId),
      )
      await expect(row).toBeVisible({ timeout: 15000 })
      await demoLogger.testCode.log(
        `New mapping product row visible: ${externalProductId}`,
      )
    })
  })

  test('[US-IAP-002 S3] duplicate provider+product id → 409 inline error', async ({
    page,
    demoLogger,
  }) => {
    const runId = Date.now()
    const externalProductId = `com.example.dup.${runId}`

    await test.step('Given: create the first mapping (apple recurring)', async () => {
      await mappingsPage.fillCreateMappingForm({
        provider: 'apple',
        externalProductId,
        entitlementKey: `iap-dup-first-${runId}`,
        bucketName: SEED_BUCKET_NAME,
        billingType: 'recurring',
        billingPeriod: 'monthly',
        pointRuleTriggers: ['subscription_initial', 'subscription_renewal'],
        pointsAmount: 50,
      })
      await mappingsPage.submitCreateMapping()
      await mappingsPage.expectCreateMappingFormClosed()
      await demoLogger.testCode.log('First (seed) mapping created for duplicate test')
    })

    await test.step('When: re-create with the SAME provider + externalProductId', async () => {
      // Fresh entitlementKey — the unique constraint is on provider +
      // external_product_id, NOT entitlement_key.
      await mappingsPage.fillCreateMappingForm({
        provider: 'apple',
        externalProductId,
        entitlementKey: `iap-dup-second-${runId}`,
        bucketName: SEED_BUCKET_NAME,
        billingType: 'recurring',
        billingPeriod: 'monthly',
        pointRuleTriggers: ['subscription_initial', 'subscription_renewal'],
        pointsAmount: 50,
      })
      await mappingsPage.submitCreateMapping()
      await demoLogger.testCode.log('Duplicate create submitted')
    })

    await test.step('Then: 409 inline error visible + form stays on the page', async () => {
      // Assert the inline error region, NOT a toast; the form must remain open on failed submit.
      await mappingsPage.expectCreateMappingDuplicateError()
      await mappingsPage.expectCreateMappingFormOpen()
      await demoLogger.testCode.log(
        '409 duplicate inline error surfaced; form stayed on the page',
      )
    })
  })
})
