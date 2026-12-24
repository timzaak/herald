// Seeds go through DB inserts (execPgSql), not the API, because POST /invoices forces provider='manual'.

import { execSync } from 'node:child_process'
import { randomUUID } from 'node:crypto'
import { Page, expect } from '@playwright/test'


const POSTGRES_CONTAINER = 'cas-demo-postgres'


export interface ExternalInvoiceOptions {
  provider: 'stripe' | 'creem'
  externalInvoiceId?: string
  externalOrderId?: string
  externalHostedUrl?: string
  externalPdfUrl?: string
  status?: string
  currency?: string
  total?: number
  accountId?: string
}

export interface ExternalInvoiceResult {
  id: string
  invoiceNumber: string
  provider: string
  externalInvoiceId?: string
}

export interface CreemPaymentAttemptOptions {
  userEmail: string
  targetType?: string
  targetId?: string
  amount?: number
  currency?: string
  status?: string
}

export interface CreemPaymentAttemptResult {
  id: string
  paymentProvider: string
}


// ON_ERROR_STOP makes psql exit non-zero on SQL errors; without it a NOT NULL/FK violation exits 0 and
// leaves the caller with a phantom id (root cause of a past Creem fallback test timeout).
function execPgSql(query: string): string {
  return execSync(
    `docker exec -i ${POSTGRES_CONTAINER} psql -U postgres -d herald_demo -t -A --set ON_ERROR_STOP=on`,
    {
      input: query,
      encoding: 'utf-8',
      timeout: 10000,
    },
  ).trim()
}


// Stripe invoices need externalHostedUrl/externalPdfUrl set; Creem leaves both unset.
export function seedExternalInvoice(
  realmId: string,
  options: ExternalInvoiceOptions,
): ExternalInvoiceResult {
  const id = randomUUID()
  const provider = options.provider
  const externalInvoiceId = options.externalInvoiceId ?? `ext_${provider}_${id.slice(0, 8)}`
  const invoiceNumber = `EXT-${provider.toUpperCase()}-${id.slice(0, 8)}`
  const status = options.status ?? 'issued'
  const currency = options.currency ?? 'USD'
  const total = options.total ?? 1000
  const subtotal = total
  const source = 'external_sync'

  const columns = [
    'id',
    'realm_id',
    'invoice_number',
    'source',
    'provider',
    'status',
    'currency',
    'subtotal',
    'discount_amount',
    'tax_amount',
    'shipping_amount',
    'total',
    'due_date',
    'external_invoice_id',
    'created_at',
    'updated_at',
  ]

  const values = [
    `'${id}'`,
    `'${realmId}'`,
    `'${invoiceNumber}'`,
    `'${source}'`,
    `'${provider}'`,
    `'${status}'`,
    `'${currency}'`,
    subtotal,
    '0',
    '0',
    '0',
    total,
    'NOW()',
    `'${externalInvoiceId}'`,
    'NOW()',
    'NOW()',
  ]

  if (options.accountId) {
    columns.push('account_id')
    values.push(`'${options.accountId}'`)
  }

  if (options.externalHostedUrl) {
    columns.push('external_hosted_url')
    values.push(`'${options.externalHostedUrl}'`)
  }

  if (options.externalPdfUrl) {
    columns.push('external_pdf_url')
    values.push(`'${options.externalPdfUrl}'`)
  }

  if (options.externalOrderId) {
    columns.push('external_order_id')
    values.push(`'${options.externalOrderId}'`)
  }

  const sql = `INSERT INTO invoice (${columns.join(', ')}) VALUES (${values.join(', ')})`
  execPgSql(sql)

  return {
    id,
    invoiceNumber,
    provider,
    externalInvoiceId,
  }
}


// Row constraints: target_type must be 'entitlement_mapping' (CHECK constraint + purchase-history filter);
// target_id must reference a real provider_entitlement_mappings row (list JOIN), status='Succeeded' and
// provider='creem' for purchase history / Invoice button / eligibility verdict.
export function seedCreemPaymentAttempt(
  realmId: string,
  options: CreemPaymentAttemptOptions,
): CreemPaymentAttemptResult {
  const userId = execPgSql(
    `SELECT id FROM account WHERE email = '${options.userEmail}' AND realm_id = '${realmId}'`,
  )
  if (!userId) {
    throw new Error(`User not found: ${options.userEmail} in realm ${realmId}`)
  }


  // Prefers a Creem one_time mapping; a real row keeps the purchase-history JOIN product columns populated.
  let mappingId = execPgSql(
    `SELECT id FROM provider_entitlement_mappings WHERE realm_id = '${realmId}' AND billing_type = 'one_time' AND enabled = true AND payment_provider = 'creem' ORDER BY created_at LIMIT 1`,
  )
  if (!mappingId) {
    mappingId = execPgSql(
      `SELECT id FROM provider_entitlement_mappings WHERE realm_id = '${realmId}' AND billing_type = 'one_time' AND enabled = true ORDER BY created_at LIMIT 1`,
    )
  }
  if (!mappingId) {
    // Provider sync is not available DB-direct, so when no one_time mapping exists a throwaway Creem mapping is
    // created (deterministic via ON CONFLICT; exists only to satisfy the purchase-history JOIN).
    mappingId = randomUUID()
    execPgSql(
      `INSERT INTO provider_entitlement_mappings (id, realm_id, payment_provider, external_product_id, external_price_id, entitlement_key, billing_type, enabled, provider_product_info, synced_at) ` +
        `VALUES ('${mappingId}'::uuid, '${realmId}', 'creem', 'demo-creem-one-time-fallback', NULL, 'one-time-fallback', 'one_time', TRUE, '{}'::jsonb, NOW()) ` +
        `ON CONFLICT (realm_id, payment_provider, external_product_id, external_price_id) DO UPDATE SET enabled = TRUE, synced_at = NOW() RETURNING id`,
    )
    // Re-select is the robust read (RETURNING runs inside the same ON CONFLICT DO UPDATE statement).
    mappingId = execPgSql(
      `SELECT id FROM provider_entitlement_mappings WHERE realm_id = '${realmId}' AND payment_provider = 'creem' AND external_product_id = 'demo-creem-one-time-fallback' AND billing_type = 'one_time' AND enabled = true LIMIT 1`,
    )
  }
  if (!mappingId) {
    throw new Error(
      `No enabled one_time provider_entitlement_mappings row found for realm ${realmId}`,
    )
  }

  const id = randomUUID()
  const targetType = 'entitlement_mapping'
  const amount = options.amount ?? 1000
  const currency = options.currency ?? 'USD'
  const status = options.status ?? 'Succeeded'
  const providerReference = `creem_demo_${id.slice(-3)}`
  // provider_status='paid' mirrors a real Creem webhook; completed_at is required for the row to read as completed.
  const providerStatus = 'paid'

  const sql =
    `INSERT INTO payment_attempts ` +
    `(id, realm_id, user_id, payment_provider, target_type, target_id, amount, currency, status, provider_reference, provider_status, metadata, expires_at, completed_at, created_at, updated_at) ` +
    `VALUES ('${id}', '${realmId}', '${userId}'::uuid, 'creem', '${targetType}', '${mappingId}'::uuid, ${amount}, '${currency}', '${status}', '${providerReference}', '${providerStatus}', NULL, NOW() + INTERVAL '1 hour', NOW(), NOW(), NOW())`
  execPgSql(sql)

  return {
    id,
    paymentProvider: 'creem',
  }
}


// Prerequisite: user is on the invoice admin page.
export async function openPolicyConfigDialog(page: Page): Promise<void> {
  await page.getByTestId('policy-config-button').click()
  await expect(page.getByTestId('invoice-policy-form-dialog')).toBeVisible({
    timeout: 5000,
  })
}

// Prerequisite: user is on the invoice admin page.
export async function setInvoicePolicy(
  page: Page,
  policy: 'provider_first' | 'manual_only' | 'none',
): Promise<void> {
  await openPolicyConfigDialog(page)

  await page.getByTestId('invoice-policy-select').click()
  const optionLabel = policy === 'provider_first' ? 'Provider First' : policy === 'manual_only' ? 'Manual Only' : 'Disabled'
  await page.getByRole('option', { name: optionLabel }).click()

  await page.getByTestId('invoice-policy-save-button').click()

  await expect(page.getByTestId('invoice-policy-form-dialog')).toBeHidden({
    timeout: 10000,
  })
}

// Prerequisite: user is on the invoice admin page.
export async function toggleProviderCapability(
  page: Page,
  provider: string,
  enabled: boolean,
): Promise<void> {
  await openPolicyConfigDialog(page)

  const switchLocator = page.getByTestId(`invoice-policy-${provider}-switch`)

  const currentState = await switchLocator.isChecked()
  if (currentState !== enabled) {
    await switchLocator.click()
  }

  await page.getByTestId('invoice-policy-save-button').click()

  await expect(page.getByTestId('invoice-policy-form-dialog')).toBeHidden({
    timeout: 10000,
  })
}


// The provider column shows a Badge label ("Manual" for manual); asserted within the row.
export async function verifyProviderColumnInRow(
  row: import('@playwright/test').Locator,
  provider: string,
): Promise<void> {
  const label = provider === 'manual' ? 'Manual' : provider.charAt(0).toUpperCase() + provider.slice(1)
  // Provider cell is index 4 (after #, Invoice Number, Buyer, Source); targeting the <td> avoids strict-mode
  // collisions when the label text (e.g. "Manual") appears in both Source and Provider columns.
  const providerCell = row.locator('td').nth(4)
  await expect(providerCell).toBeVisible({ timeout: 10000 })
  await expect(providerCell.getByText(label, { exact: true })).toBeVisible()
}


// Prerequisite: user is on the invoice admin page. External rows allow only View / View-in-Provider actions.
export async function verifyExternalInvoiceActions(
  page: Page,
  invoiceId: string,
): Promise<void> {
  await page.getByTestId(`invoice-actions-menu-${invoiceId}`).click()

  await expect(page.getByTestId(`invoice-view-${invoiceId}`)).toBeVisible()

  await expect(page.getByTestId(`invoice-edit-${invoiceId}`)).not.toBeVisible()

  await expect(page.getByTestId(`invoice-issue-${invoiceId}`)).not.toBeVisible()

  await expect(page.getByTestId(`invoice-void-${invoiceId}`)).not.toBeVisible()

  await expect(page.getByTestId(`invoice-mark-paid-${invoiceId}`)).not.toBeVisible()

  // "View in Provider" is not asserted: not all external invoices have URLs.
  await page.keyboard.press('Escape')
}


// Prerequisite: invoice detail dialog open; banner reads "This invoice is managed by {Provider}".
export async function verifyProviderBannerInDetail(
  page: Page,
  provider: string,
): Promise<void> {
  const banner = page.getByTestId('invoice-external-provider-banner')
  await expect(banner).toBeVisible()
  const label = provider.charAt(0).toUpperCase() + provider.slice(1)
  await expect(banner).toContainText(label)
}

// Prerequisite: invoice detail dialog open (manual invoices show no provider banner).
export async function verifyNoProviderBannerInDetail(
  page: Page,
): Promise<void> {
  await expect(page.getByTestId('invoice-external-provider-banner')).not.toBeVisible()
}
