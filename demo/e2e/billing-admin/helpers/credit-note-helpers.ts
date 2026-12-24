// All amounts are cents in DB/code; UI amount inputs use major units ("50.00" for 5000 cents).

import { execSync } from 'node:child_process'
import { randomUUID } from 'node:crypto'
import { Page, expect } from '@playwright/test'
import {
  createInvoice,
  issueInvoice,
  markPaidInvoice,
  type InvoiceCreateData,
} from './invoice-helpers'

const POSTGRES_CONTAINER = 'cas-demo-postgres'

export interface ManualCreditNoteOptions {
  amount: number
  currency?: string
  reason?: string
  createdByUserId?: string
}

export interface StripeCreditNoteOptions {
  amount: number
  currency?: string
  externalCreditNoteId?: string
}

export interface PaidExternalInvoiceOptions {
  provider: 'stripe' | 'creem'
  externalInvoiceId?: string
  externalOrderId?: string
  externalHostedUrl?: string
  externalPdfUrl?: string
  currency?: string
  total?: number
  accountId?: string
}

export interface PaidExternalInvoiceResult {
  id: string
  invoiceNumber: string
  provider: string
  externalInvoiceId: string
}

// ON_ERROR_STOP makes psql exit non-zero on SQL errors so failed INSERT/SELECT surfaces via execSync.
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

export function getInvoiceIdByNumber(realmId: string, invoiceNumber: string): string {
  const id = execPgSql(
    `SELECT id FROM invoice WHERE realm_id = '${realmId}' AND invoice_number = '${invoiceNumber}'`,
  )
  if (!id) {
    throw new Error(`Invoice not found: ${invoiceNumber} in realm ${realmId}`)
  }
  return id
}

export function getAccountIdByEmail(realmId: string, email: string): string {
  const id = execPgSql(
    `SELECT id FROM account WHERE realm_id = '${realmId}' AND email = '${email}'`,
  )
  if (!id) {
    throw new Error(`Account not found: ${email} in realm ${realmId}`)
  }
  return id
}

// Prerequisite: logged in as realm admin on the invoice admin page.
export async function createAndPayManualInvoice(
  page: Page,
  realmId: string,
  data: InvoiceCreateData,
): Promise<string> {
  const invoiceNumber = await createInvoice(page, realmId, data)
  await issueInvoice(page, invoiceNumber)
  await markPaidInvoice(page, invoiceNumber)
  return invoiceNumber
}

export async function openInvoiceDetailDialogByNumber(
  page: Page,
  invoiceNumber: string,
): Promise<void> {
  const row = page.locator('tr').filter({ hasText: invoiceNumber }).first()
  await expect(row).toBeVisible({ timeout: 10000 })

  const menuButton = row.getByRole('button', { name: 'Open menu' })
  await menuButton.click()
  await page.getByRole('menuitem', { name: 'View' }).click()

  await expect(page.getByTestId('invoice-detail-dialog')).toBeVisible({ timeout: 10000 })
}

export async function closeInvoiceDetailDialog(page: Page): Promise<void> {
  const dialog = page.getByTestId('invoice-detail-dialog')
  const isVisible = await dialog.isVisible().catch(() => false)
  if (!isVisible) {
    return
  }
  await page.keyboard.press('Escape')
  await expect(dialog).toBeHidden({ timeout: 5000 })
}

// Prerequisite: invoice detail dialog open and record-refund button visible.
// amount is in MAJOR currency units (50 = $50.00 = 5000 cents).
export async function recordRefundViaDialog(
  page: Page,
  { amount, reason }: { amount: number; reason: string },
): Promise<void> {
  await page.getByTestId('record-refund-button').click()
  await expect(page.getByTestId('record-refund-dialog')).toBeVisible({ timeout: 5000 })

  await page.getByTestId('record-refund-amount-input').fill(amount.toFixed(2))
  await page.getByTestId('record-refund-reason-input').fill(reason)
  await page.getByTestId('record-refund-submit-button').click()

  await expect(page.getByTestId('record-refund-dialog')).toBeHidden({ timeout: 10000 })
}

export async function verifyRefundChipInAdminTable(
  page: Page,
  realmId: string,
  invoiceNumber: string,
): Promise<void> {
  const invoiceId = getInvoiceIdByNumber(realmId, invoiceNumber)
  await expect(page.getByTestId(`invoice-refund-chip-${invoiceId}`)).toBeVisible({
    timeout: 10000,
  })
}

// amount is in CENTS here (unlike major units in recordRefundViaDialog); formatted for the assertion.
export async function verifyCreditNoteInManualList(
  page: Page,
  { amount, reason }: { amount: number; reason: string },
): Promise<void> {
  const list = page.getByTestId('credit-note-list-manual')
  await expect(list).toBeVisible({ timeout: 10000 })

  const formattedAmount = formatCurrencyMajor(amount)
  await expect(list).toContainText(formattedAmount)
  await expect(list).toContainText(reason)
}

// options.amount is in cents; also updates the invoice refund aggregates.
export function seedManualCreditNote(
  realmId: string,
  invoiceNumber: string,
  options: ManualCreditNoteOptions,
): void {
  const invoiceId = getInvoiceIdByNumber(realmId, invoiceNumber)
  const id = randomUUID()
  const amount = options.amount
  const currency = options.currency ?? 'USD'
  const reason = options.reason ?? 'Demo manual refund'

  execPgSql(`
    INSERT INTO credit_note (
      id, invoice_id, realm_id, amount, currency, source, status, memo, created_at
    ) VALUES (
      '${id}', '${invoiceId}'::uuid, '${realmId}', ${amount}, '${currency}', 'manual', 'active', '${reason}', NOW()
    );
    UPDATE invoice
    SET amount_refunded = amount_refunded + ${amount},
        amount_remaining = amount_remaining - ${amount},
        updated_at = NOW()
    WHERE id = '${invoiceId}'::uuid;
  `)
}

// options.amount is in cents; also updates the invoice refund aggregates.
export function seedStripeCreditNote(
  realmId: string,
  invoiceNumber: string,
  options: StripeCreditNoteOptions,
): void {
  const invoiceId = getInvoiceIdByNumber(realmId, invoiceNumber)
  const id = randomUUID()
  const amount = options.amount
  const currency = options.currency ?? 'USD'
  const externalCreditNoteId = options.externalCreditNoteId ?? `cn_${randomUUID().slice(0, 8)}`

  execPgSql(`
    INSERT INTO credit_note (
      id, invoice_id, realm_id, amount, currency, source, status, external_credit_note_id, created_at
    ) VALUES (
      '${id}', '${invoiceId}'::uuid, '${realmId}', ${amount}, '${currency}', 'stripe', 'active', '${externalCreditNoteId}', NOW()
    );
    UPDATE invoice
    SET amount_refunded = amount_refunded + ${amount},
        amount_remaining = amount_remaining - ${amount},
        updated_at = NOW()
    WHERE id = '${invoiceId}'::uuid;
  `)
}

// Forces status='paid' with amount_remaining=total so credit-note webhooks pass the amount <= amount_remaining validation.
export function seedPaidExternalInvoice(
  realmId: string,
  options: PaidExternalInvoiceOptions,
): PaidExternalInvoiceResult {
  const id = randomUUID()
  const provider = options.provider
  const externalInvoiceId = options.externalInvoiceId ?? `ext_${provider}_${id.slice(0, 8)}`
  const invoiceNumber = `EXT-${provider.toUpperCase()}-${id.slice(0, 8)}`
  const currency = options.currency ?? 'USD'
  const total = options.total ?? 1000
  const source = 'external_sync'
  const status = 'paid'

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
    'amount_refunded',
    'amount_remaining',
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
    total,
    '0',
    '0',
    '0',
    total,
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

function formatCurrencyMajor(cents: number): string {
  return (cents / 100).toFixed(2)
}
