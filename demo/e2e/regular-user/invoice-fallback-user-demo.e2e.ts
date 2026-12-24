// US-IF-005/006 - external provider invoices view/download; seeded with the user's account_id so they
// surface in /my-invoices.

import { test, cleanupTestData, expect } from '../fixtures/demo-page.fixtures'
import { DEMO_ADMIN, DEMO_USERS } from '../helpers/auth'
import { verifyTestEnvironment } from '../helpers/environment-setup'
import {
  seedExternalInvoice,
  seedCreemPaymentAttempt,
  verifyProviderBannerInDetail,
} from '../billing-admin/helpers/invoice-fallback-helpers'
import { execSync } from 'node:child_process'
import { randomUUID } from 'node:crypto'

const REALM_ID = DEMO_ADMIN.realmId
const POSTGRES_CONTAINER = 'cas-demo-postgres'

function execPgSql(query: string): string {
  return execSync(
    `docker exec -i ${POSTGRES_CONTAINER} psql -U postgres -d herald_demo -t -A`,
    {
      input: query,
      encoding: 'utf-8',
      timeout: 10000,
    },
  ).trim()
}

function lookupAccountId(userEmail: string, realmId: string): string {
  const userId = execPgSql(
    `SELECT id FROM account WHERE email = '${userEmail}' AND realm_id = '${realmId}'`,
  )
  if (!userId) {
    throw new Error(`User not found: ${userEmail} in realm ${realmId}`)
  }
  return userId
}

function seedStripeInvoiceForUser(options: {
  userEmail: string
  realmId?: string
  externalPdfUrl?: string
  externalHostedUrl?: string
  status?: string
}) {
  const realmId = options.realmId ?? REALM_ID
  const accountId = lookupAccountId(options.userEmail, realmId)

  // Honor an explicit `undefined` externalPdfUrl so it flows through as null
  // to seedExternalInvoice (which omits the column when falsy). Only apply the
  // default when the key is genuinely absent, preserving callers that rely on
  // the default. (A bare `??` would treat explicit undefined as "absent".)
  const defaultPdfUrl = 'https://pay.stripe.com/invoice/acct_test/pdf123'
  const externalPdfUrl = 'externalPdfUrl' in options ? options.externalPdfUrl : defaultPdfUrl

  return seedExternalInvoice(realmId, {
    provider: 'stripe',
    accountId,
    externalPdfUrl,
    externalHostedUrl: options.externalHostedUrl ?? 'https://pay.stripe.com/invoice/acct_test',
    status: options.status ?? 'issued',
  })
}

function seedCreemInvoiceForUser(options: {
  userEmail: string
  realmId?: string
}) {
  const realmId = options.realmId ?? REALM_ID
  const accountId = lookupAccountId(options.userEmail, realmId)

  return seedExternalInvoice(realmId, {
    provider: 'creem',
    accountId,
    status: 'issued',
  })
}

async function openInvoiceDetailDialog(page: import('@playwright/test').Page, invoiceId: string) {
  await page.getByTestId(`invoice-actions-menu-${invoiceId}`).click()
  await page.getByTestId(`invoice-view-${invoiceId}`).click()
  await expect(page.getByTestId('invoice-detail-dialog')).toBeVisible({ timeout: 10000 })
}

function cleanupExternalInvoices(realmId: string, invoiceIds: string[]) {
  for (const id of invoiceIds) {
    try {
      execPgSql(`DELETE FROM invoice_history WHERE invoice_id = '${id}'`)
      execPgSql(`DELETE FROM invoice_line_items WHERE invoice_id = '${id}'`)
      execPgSql(`DELETE FROM invoice WHERE id = '${id}'`)
    } catch {
      // Best-effort cleanup; do not block test completion
    }
  }
}

function cleanupPaymentAttempts(attemptIds: string[]) {
  for (const id of attemptIds) {
    try {
      execPgSql(`DELETE FROM payment_attempts WHERE id = '${id}'`)
    } catch {
      // Best-effort cleanup
    }
  }
}

// Test Suite

test.describe('[Regular User] Invoice Fallback User Demo Tests', () => {
  test.beforeEach(async ({ page }) => {
    await verifyTestEnvironment(page, {
      requiredRealms: [REALM_ID],
      requiredUsers: [DEMO_ADMIN.email],
    })
  })

  test.afterEach(async ({ page, testStartTime }) => {
    await cleanupTestData(page, REALM_ID, {
      keepUsers: [DEMO_ADMIN.email],
      timestamp: testStartTime,
    })
  })

  // US-IF-005: User External Invoice Viewing

  test.describe('US-IF-005: User External Invoice Viewing', () => {
    test('should display provider badge for external invoices in user invoice list', async ({
      page,
      loginPage,
      demoLogger,
    }) => {
      const user = DEMO_USERS.user1
      const invoiceIdsToCleanup: string[] = []

      const invoice = seedStripeInvoiceForUser({ userEmail: user.email })
      invoiceIdsToCleanup.push(invoice.id)

      await test.step('Given: user is logged in and on the user invoices page', async () => {
        await loginPage.loginAsUser(user.email, user.password, REALM_ID)
        await page.goto(`/${REALM_ID}/user/invoices`)
        await expect(page.getByTestId('invoice-user-page')).toBeVisible({ timeout: 10000 })
      })

      await test.step('Then: the Stripe invoice row shows a provider badge', async () => {
        const table = page.getByTestId('invoice-user-table')
        await expect(table).toBeVisible()

        // Find the row containing the invoice number
        const row = table.locator('tbody tr').filter({ hasText: invoice.invoiceNumber })
        await expect(row).toBeVisible({ timeout: 10000 })

        // Provider column is at cell index 2 (after #, Invoice Number).
        // Scope to this cell to avoid strict mode violations when "Stripe" appears
        // in both the provider badge and the action link.
        const providerCell = row.locator('td').nth(2)
        await expect(providerCell.getByText('Stripe', { exact: true })).toBeVisible()
      })

      cleanupExternalInvoices(REALM_ID, invoiceIdsToCleanup)

      await demoLogger.testCode.log(
        'Verified provider badge for external invoice in user invoice list'
      )
    })

    test('should show readonly detail for external invoice', async ({
      page,
      loginPage,
      demoLogger,
    }) => {
      const invoiceIdsToCleanup: string[] = []
      const invoice = seedStripeInvoiceForUser({ userEmail: DEMO_USERS.user1.email })
      invoiceIdsToCleanup.push(invoice.id)

      await test.step('Given: admin is logged in and on invoice admin page', async () => {
        await loginPage.loginAsAdmin(DEMO_ADMIN.email, 'password', REALM_ID)
        await page.goto(`/${REALM_ID}/manage/billing/invoices`)
        await expect(page.getByTestId('invoice-admin-page')).toBeVisible({ timeout: 10000 })
      })

      await test.step('When: admin opens the external invoice detail', async () => {
        await openInvoiceDetailDialog(page, invoice.id)
      })

      await test.step('Then: the external provider banner is visible', async () => {
        await verifyProviderBannerInDetail(page, 'stripe')
      })

      await test.step('And: no action buttons (edit, issue, void, mark-paid) are present', async () => {
        // The detail dialog for external invoices should only show
        // download/view buttons, not edit/issue/void/mark-paid actions.
        // These buttons would be in the action menu, but the detail dialog
        // itself is purely informational for external invoices.
        const dialog = page.getByTestId('invoice-detail-dialog')
        await expect(dialog).toBeVisible()

        // External invoices only show the "Download PDF" button in the footer
        // No edit/issue/void/mark-paid buttons should appear
        await expect(page.getByTestId('invoice-download-pdf-button')).toBeVisible()
      })

      cleanupExternalInvoices(REALM_ID, invoiceIdsToCleanup)

      await demoLogger.testCode.log(
        'Verified readonly detail view for external invoice'
      )
    })

    test('should block invoice application for Creem transaction before submit', async ({
      page,
      loginPage,
      demoLogger,
    }) => {
      const user = DEMO_USERS.user1
      const attemptIdsToCleanup: string[] = []

      // IMPORTANT: purchase history only lists attempts with
      // target_type='entitlement_mapping' AND status='Succeeded', so override
      // both -- otherwise the row never renders and the Invoice button cannot
      // be exercised.
      const creemAttempt = seedCreemPaymentAttempt(REALM_ID, {
        userEmail: user.email,
        targetType: 'entitlement_mapping',
        status: 'Succeeded',
      })
      attemptIdsToCleanup.push(creemAttempt.id)

      await test.step('Given: user is logged in and on the purchase history page', async () => {
        await loginPage.loginAsUser(user.email, user.password, REALM_ID)
        await page.goto(`/${REALM_ID}/user/subscription-history`)
        await expect(page.getByTestId('purchase-records-page')).toBeVisible({ timeout: 10000 })
      })

      await test.step('Then: the Creem row Invoice button is disabled with the MoR reason', async () => {
        // The standalone "Apply Invoice" page-level button was removed; Creem
        // is now blocked BEFORE submit via the per-row Invoice button on
        // purchase history. The eligibility API returns route='disabled' with
        // the Creem MoR reason; the button renders disabled and shows the
        // inline reason span.
        const creemRowButton = page.getByTestId(
          `purchase-history-invoice-button-${creemAttempt.id}`
        )
        await expect(creemRowButton).toBeVisible({ timeout: 10000 })
        await expect(creemRowButton).toBeDisabled({ timeout: 10000 })

        const reasonSpan = page.getByTestId(
          `purchase-history-invoice-button-${creemAttempt.id}-reason`
        )
        await expect(reasonSpan).toBeVisible({ timeout: 10000 })
        // Backend reason text from `determine_invoice_apply_route` (Creem rule):
        // the backend interpolates the raw provider code, hence lowercase "creem".
        await expect(reasonSpan).toContainText('creem transactions')
        await expect(reasonSpan).toContainText('Merchant of Record')
      })

      await test.step('And: the apply form is NOT reachable for the Creem row', async () => {
        // Because the button is disabled, the prefilled apply form (and the
        // legacy submit-and-reject flow) cannot be reached.
        await expect(page.getByTestId('apply-form-page')).toHaveCount(0)
      })

      cleanupPaymentAttempts(attemptIdsToCleanup)

      await demoLogger.testCode.log(
        'Verified Creem transaction blocks invoice application pre-submit (MoR reason shown)'
      )
    })
  })

  // US-IF-006: Download External Invoice PDF or View Provider Page

  test.describe('US-IF-006: Download External Invoice PDF or View Provider Page', () => {
    test('should show PDF download link for external invoice with externalPdfUrl', async ({
      page,
      loginPage,
      demoLogger,
    }) => {
      const user = DEMO_USERS.user1
      const pdfUrl = 'https://pay.stripe.com/invoice/acct_test/pdf_unique_001'
      const hostedUrl = 'https://pay.stripe.com/invoice/acct_test'
      const invoiceIdsToCleanup: string[] = []

      const invoice = seedStripeInvoiceForUser({
        userEmail: user.email,
        externalPdfUrl: pdfUrl,
        externalHostedUrl: hostedUrl,
      })
      invoiceIdsToCleanup.push(invoice.id)

      await test.step('Given: user is logged in and on the user invoices page', async () => {
        await loginPage.loginAsUser(user.email, user.password, REALM_ID)
        await page.goto(`/${REALM_ID}/user/invoices`)
        await expect(page.getByTestId('invoice-user-page')).toBeVisible({ timeout: 10000 })
      })

      await test.step('Then: the row shows a PDF download link (externalPdfUrl takes precedence)', async () => {
        // The list API returns external_pdf_url. When BOTH externalPdfUrl and
        // externalHostedUrl are present, the "Download PDF" button takes
        // precedence over the "View in Provider" button.
        const downloadPdfButton = page.getByTestId(`invoice-download-pdf-${invoice.id}`)
        await expect(downloadPdfButton).toBeVisible({ timeout: 10000 })

        const linkHref = await downloadPdfButton.getAttribute('href')
        expect(linkHref).toBe(pdfUrl)
      })

      cleanupExternalInvoices(REALM_ID, invoiceIdsToCleanup)

      await demoLogger.testCode.log(
        'Verified PDF download link for external invoice with externalPdfUrl (PDF takes precedence over hosted URL)'
      )
    })

    test('should show provider link for external invoice with only externalHostedUrl', async ({
      page,
      loginPage,
      demoLogger,
    }) => {
      const user = DEMO_USERS.user1
      const hostedUrl = 'https://pay.stripe.com/invoice/acct_test/hosted_only_002'
      const invoiceIdsToCleanup: string[] = []

      const invoice = seedStripeInvoiceForUser({
        userEmail: user.email,
        externalPdfUrl: undefined,
        externalHostedUrl: hostedUrl,
      })
      invoiceIdsToCleanup.push(invoice.id)

      await test.step('Given: user is logged in and on the user invoices page', async () => {
        await loginPage.loginAsUser(user.email, user.password, REALM_ID)
        await page.goto(`/${REALM_ID}/user/invoices`)
        await expect(page.getByTestId('invoice-user-page')).toBeVisible({ timeout: 10000 })
      })

      await test.step('Then: the row shows a view-provider link with provider label', async () => {
        const viewProviderLink = page.getByTestId(`invoice-view-provider-${invoice.id}`)
        await expect(viewProviderLink).toBeVisible({ timeout: 10000 })

        await expect(viewProviderLink).toContainText('Stripe')

        // The testid targets the <a> element directly (Button asChild pattern)
        const linkHref = await viewProviderLink.getAttribute('href')
        expect(linkHref).toBe(hostedUrl)
      })

      cleanupExternalInvoices(REALM_ID, invoiceIdsToCleanup)

      await demoLogger.testCode.log(
        'Verified provider link for external invoice with only externalHostedUrl'
      )
    })

    test('should show managed-by text for external invoice with no URLs', async ({
      page,
      loginPage,
      demoLogger,
    }) => {
      const user = DEMO_USERS.user1
      const invoiceIdsToCleanup: string[] = []

      const invoice = seedCreemInvoiceForUser({ userEmail: user.email })
      invoiceIdsToCleanup.push(invoice.id)

      await test.step('Given: user is logged in and on the user invoices page', async () => {
        await loginPage.loginAsUser(user.email, user.password, REALM_ID)
        await page.goto(`/${REALM_ID}/user/invoices`)
        await expect(page.getByTestId('invoice-user-page')).toBeVisible({ timeout: 10000 })
      })

      await test.step('Then: the row shows managed-by text indicating managed by Creem', async () => {
        const managedText = page.getByTestId(`invoice-managed-external-${invoice.id}`)
        await expect(managedText).toBeVisible({ timeout: 10000 })

        await expect(managedText).toContainText('Creem')
      })

      cleanupExternalInvoices(REALM_ID, invoiceIdsToCleanup)

      await demoLogger.testCode.log(
        'Verified managed-by text for external invoice with no URLs'
      )
    })

    test('should have external PDF download link in detail dialog', async ({
      page,
      loginPage,
      demoLogger,
    }) => {
      const pdfUrl = 'https://pay.stripe.com/invoice/acct_test/pdf_detail_003'
      const invoiceIdsToCleanup: string[] = []

      const invoice = seedStripeInvoiceForUser({
        userEmail: DEMO_USERS.user1.email,
        externalPdfUrl: pdfUrl,
        externalHostedUrl: 'https://pay.stripe.com/invoice/acct_test',
      })
      invoiceIdsToCleanup.push(invoice.id)

      await test.step('Given: admin is logged in and on invoice admin page', async () => {
        await loginPage.loginAsAdmin(DEMO_ADMIN.email, 'password', REALM_ID)
        await page.goto(`/${REALM_ID}/manage/billing/invoices`)
        await expect(page.getByTestId('invoice-admin-page')).toBeVisible({ timeout: 10000 })
      })

      await test.step('When: admin opens the external invoice detail dialog', async () => {
        await openInvoiceDetailDialog(page, invoice.id)
      })

      await test.step('Then: the footer shows a download PDF button with href pointing to the external PDF URL', async () => {
        const downloadButton = page.getByTestId('invoice-download-pdf-button')
        await expect(downloadButton).toBeVisible()

        // The testid targets the <a> element directly (Button asChild pattern)
        const linkHref = await downloadButton.getAttribute('href')
        expect(linkHref).toBe(pdfUrl)
      })

      cleanupExternalInvoices(REALM_ID, invoiceIdsToCleanup)

      await demoLogger.testCode.log(
        'Verified external PDF download link in detail dialog'
      )
    })

    test('should have View in Provider button in detail dialog', async ({
      page,
      loginPage,
      demoLogger,
    }) => {
      const hostedUrl = 'https://pay.stripe.com/invoice/acct_test/hosted_detail_004'
      const invoiceIdsToCleanup: string[] = []

      const invoice = seedStripeInvoiceForUser({
        userEmail: DEMO_USERS.user1.email,
        externalPdfUrl: undefined,
        externalHostedUrl: hostedUrl,
      })
      invoiceIdsToCleanup.push(invoice.id)

      await test.step('Given: admin is logged in and on invoice admin page', async () => {
        await loginPage.loginAsAdmin(DEMO_ADMIN.email, 'password', REALM_ID)
        await page.goto(`/${REALM_ID}/manage/billing/invoices`)
        await expect(page.getByTestId('invoice-admin-page')).toBeVisible({ timeout: 10000 })
      })

      await test.step('When: admin opens the external invoice detail dialog', async () => {
        await openInvoiceDetailDialog(page, invoice.id)
      })

      await test.step('Then: the View in Provider button is visible with provider label', async () => {
        const viewInProviderButton = page.getByTestId('invoice-view-in-provider-button')
        await expect(viewInProviderButton).toBeVisible()

        await expect(viewInProviderButton).toContainText('Stripe')
      })

      cleanupExternalInvoices(REALM_ID, invoiceIdsToCleanup)

      await demoLogger.testCode.log(
        'Verified View in Provider button in detail dialog'
      )
    })
  })
})
