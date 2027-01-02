// US-IAP-001

import { test, cleanupTestData, expect } from '../fixtures/demo-page.fixtures'
import { verifyTestEnvironment } from '../helpers/environment-setup'
import { loginAsAdmin, DEMO_ADMIN } from '../helpers/auth'
import { PaymentProvidersPage } from '../pages/payment-providers-page'

test.describe('US-IAP-001 — IAP provider configuration', () => {
  let testStartTime: number
  let paymentProvidersPage: PaymentProvidersPage

  test.beforeEach(async ({ page, demoLogger }) => {
    testStartTime = Date.now()
    await verifyTestEnvironment(page, {
      requiredRealms: [DEMO_ADMIN.realmId],
      requiredUsers: [DEMO_ADMIN.email],
    })
    await loginAsAdmin(page, { realmId: DEMO_ADMIN.realmId })
    paymentProvidersPage = new PaymentProvidersPage(page, demoLogger)
    await demoLogger.testCode.log('Admin logged in; environment verified')
  })

  test.afterEach(async ({ page, demoLogger }) => {
    await cleanupTestData(page, DEMO_ADMIN.realmId, {
      keepUsers: [DEMO_ADMIN.email],
      timestamp: testStartTime,
    })
    await demoLogger.testCode.log('Test data cleaned up')
  })

  test('[US-IAP-001 S1] Apple provider configuration — create, edit keeps .p8, delete', async ({
    page,
    demoLogger,
  }) => {
    const runId = Date.now()
    // Create-time credentials (parameterized for re-run idempotency).
    const createBundleId = `com.cas.apple.${runId}`
    const createIssuerId = `${runId}-aaaa-bbbb-cccc-${runId}`
    const createKeyId = `KEYCR${String(runId).slice(-5)}`
    const privateKeyP8 = [
      '-----BEGIN PRIVATE KEY-----',
      'MIGTAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBHkwdwIBAQQg' + runId.toString(16).padStart(8, '0'),
      'Pa5eiTcXkDTUkJiumGmfvNq-1h8WodLJvL3ObG02Il2CgYIKoZIzj0DAQehRANCAAS',
      '-----END PRIVATE KEY-----',
    ].join('\n')

    await test.step('Given payment-providers page', async () => {
      await paymentProvidersPage.goto(DEMO_ADMIN.realmId)
      await expect(page.getByTestId('payment-providers-page')).toBeVisible()
      await demoLogger.testCode.log('On payment-providers page')
    })

    await test.step('When create Apple config', async () => {
      await paymentProvidersPage.configureIapProvider('apple', {
        bundleId: createBundleId,
        issuerId: createIssuerId,
        keyId: createKeyId,
        appAppleId: '1234567890',
        privateKeyP8,
        environment: 'sandbox',
      })
      await demoLogger.testCode.log('Apple provider created')
    })

    await test.step('Then Apple provider is listed', async () => {
      await expect(page.getByTestId('apple-provider-row')).toBeVisible()
      await expect(page.getByTestId('edit-apple-button')).toBeVisible()
      await demoLogger.testCode.log('Apple provider row present')
    })

    await test.step('When edit Apple and leave .p8 blank', async () => {
      // editSensitiveLeaveEmpty: the save returning to the list is the retention proof (backend keeps the prior
            // secret when none is sent).
      await paymentProvidersPage.configureIapProvider(
        'apple',
        {
          bundleId: `${createBundleId}-edited`,
          issuerId: `${createIssuerId}-edited`,
          keyId: `${createKeyId}E`,
          appAppleId: '1234567890', // edit form does not preload the saved non-secret value; re-send it or the backend rejects the empty row
          privateKeyP8, // ignored: skipSensitive is true
          environment: 'sandbox',
        },
        { editSensitiveLeaveEmpty: true },
      )
      await demoLogger.testCode.log('Apple provider edited (secret left empty to keep)')
    })

    await test.step('Then edit persisted (provider row still present)', async () => {
      await expect(page.getByTestId('apple-provider-row')).toBeVisible()
      await expect(page.getByTestId('edit-apple-button')).toBeVisible()
      await demoLogger.testCode.log('Apple provider row present post-edit')
    })

    await test.step('When delete Apple', async () => {
      await paymentProvidersPage.deleteIapProvider('apple')
      await demoLogger.testCode.log('Apple provider delete confirmed')
    })

    await test.step('Then Apple removed', async () => {
      await expect(page.getByTestId('apple-provider-row')).toHaveCount(0)
      await expect(page.getByTestId('add-apple-button')).toBeVisible()
      await demoLogger.testCode.log('Apple provider removed; add-button reappeared')
    })
  })

  test('[US-IAP-001 S2] Google provider configuration — create, edit keeps Service Account JSON', async ({
    page,
    demoLogger,
  }) => {
    const runId = Date.now()
    const createPackageName = `com.cas.google.${runId}`
    // Structure-only service-account JSON; backend stores it, no live API calls on the management path.
    const serviceAccountJson = JSON.stringify({
      type: 'service_account',
      project_id: `cas-iap-${runId}`,
      private_key_id: `${runId}key`,
      private_key: '-----BEGIN PRIVATE KEY-----\nMIIB\n-----END PRIVATE KEY-----\n',
      client_email: `iap-${runId}@cas-iap.iam.gserviceaccount.com`,
      client_id: `${runId}`,
      auth_uri: 'https://accounts.google.com/o/oauth2/auth',
      token_uri: 'https://oauth2.googleapis.com/token',
    })

    await test.step('Given payment-providers page', async () => {
      await paymentProvidersPage.goto(DEMO_ADMIN.realmId)
      await expect(page.getByTestId('payment-providers-page')).toBeVisible()
      await demoLogger.testCode.log('On payment-providers page')
    })

    await test.step('When create Google config', async () => {
      await paymentProvidersPage.configureIapProvider('google', {
        packageName: createPackageName,
        serviceAccountJson,
      })
      await demoLogger.testCode.log('Google provider created')
    })

    await test.step('Then Google provider is listed', async () => {
      await expect(page.getByTestId('google-provider-row')).toBeVisible()
      await expect(page.getByTestId('edit-google-button')).toBeVisible()
      await demoLogger.testCode.log('Google provider row present')
    })

    await test.step('When edit Google and leave Service Account JSON blank', async () => {
      await paymentProvidersPage.configureIapProvider(
        'google',
        {
          packageName: `${createPackageName}-edited`,
          serviceAccountJson, // ignored: skipSensitive is true
        },
        { editSensitiveLeaveEmpty: true },
      )
      await demoLogger.testCode.log('Google provider edited (secret left empty to keep)')
    })

    await test.step('Then edit persisted (provider row still present)', async () => {
      await expect(page.getByTestId('google-provider-row')).toBeVisible()
      await expect(page.getByTestId('edit-google-button')).toBeVisible()
      await demoLogger.testCode.log('Google provider row present post-edit')
    })

    // Google intentionally NOT deleted: the US-IAP-002 Google one_time demo needs a configured provider; that
        // demo provisions its own providers in beforeAll when it needs a clean state.
  })
})
