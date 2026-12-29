import type { InvoiceSource, InvoiceStatus, PaymentAttemptStatus } from '@/lib/api-generated'
import type { InvoiceLineItemFormData } from '@/lib/schemas/invoice-forms'
import { m } from '@/paraglide/messages'

export const INVOICE_PAGE_SIZE = 20

export const PDF_DOWNLOADABLE_STATUSES = new Set(['issued', 'paid', 'overdue'])

type InvoicePdfFetcher = (options: {
  path: { invoiceId: string }
  responseType: 'blob'
}) => Promise<{ data?: unknown; error?: unknown }>

/**
 * Shared SDK→Blob adapter for invoice PDF download (UX-15). Passes the
 * axios-native `responseType` through (the generated SDK Options type does
 * not expose it yet), unwraps the { data, error } envelope, returns the blob.
 */
export async function fetchInvoicePdfBlob(
  fetcher: InvoicePdfFetcher,
  invoiceId: string
): Promise<Blob> {
  const { data, error } = await fetcher({ path: { invoiceId }, responseType: 'blob' })
  if (error) throw error
  return data as Blob
}

const INVOICE_STATUS_LABELS: Record<InvoiceStatus, string> = {
  draft: m['billing.invoice_status_draft'](),
  issued: m['billing.invoice_status_issued'](),
  paid: m['billing.invoice_status_paid'](),
  void: m['billing.invoice_status_void'](),
  overdue: m['billing.invoice_status_overdue'](),
}

export function getInvoiceStatusLabel(status: InvoiceStatus): string {
  return INVOICE_STATUS_LABELS[status]
}

export const INVOICE_STATUS_COLORS: Record<InvoiceStatus, string> = {
  draft: 'secondary',
  issued: 'default',
  paid: 'default',
  void: 'destructive',
  overdue: 'destructive',
}

const INVOICE_SOURCE_LABELS: Record<InvoiceSource, string> = {
  admin_manual: m['billing.invoice_source_manual'](),
  user_application: m['billing.invoice_source_application'](),
  external_sync: m['billing.invoice_source_external'](),
}

export function getInvoiceSourceLabel(source: InvoiceSource): string {
  return INVOICE_SOURCE_LABELS[source]
}

export function formatInvoiceAmount(amount: number, currency: string): string {
  const value = amount / 100
  try {
    return new Intl.NumberFormat(undefined, {
      style: 'currency',
      currency,
      minimumFractionDigits: 2,
      maximumFractionDigits: 2,
    }).format(value)
  } catch {
    return `${currency.toUpperCase()} ${value.toFixed(2)}`
  }
}

/**
 * Formatted amount when present, else the shared "price set at checkout"
 * fallback. Single decision point — do not re-test inline elsewhere.
 */
export function formatOptionalPrice(amount?: number | null, currency?: string | null): string {
  return amount != null && currency
    ? formatInvoiceAmount(amount, currency)
    : m['points.purchase_price_at_checkout']()
}

export function displayPriceToCents(value: string): number {
  return Math.round(parseFloat(value) * 100)
}

export function centsToDisplayPrice(cents: number): string {
  return (cents / 100).toFixed(2)
}

export function getPaymentStatusLabel(status: PaymentAttemptStatus): string {
  const labels = {
    Pending: m['purchase.awaiting'],
    RequiresAction: m['points.payment_action_required'],
    Succeeded: m['purchase.paid'],
    Failed: m['points.payment_failed_title'],
    Cancelled: m['points.payment_cancelled_title'],
    Expired: m['points.payment_expired_title'],
  }
  return labels[status]()
}

export function getPaymentStatusBadgeVariant(
  status: PaymentAttemptStatus
): 'default' | 'secondary' | 'destructive' | 'outline' {
  switch (status) {
    case 'Succeeded':
      return 'default'
    case 'Pending':
    case 'RequiresAction':
      return 'secondary'
    case 'Failed':
      return 'destructive'
    case 'Cancelled':
    case 'Expired':
      return 'outline'
  }
}

/** Extract display price from providerProductInfo (Stripe/Creem); `null` when undeterminable. */
export function extractProviderPrice(
  providerProductInfo: unknown
): { amount: number; currency: string } | null {
  if (!providerProductInfo || typeof providerProductInfo !== 'object') return null
  const info = providerProductInfo as Record<string, unknown>

  // Stripe: { price_data: { unit_amount, currency } }
  if (info.price_data && typeof info.price_data === 'object') {
    const priceData = info.price_data as Record<string, unknown>
    if (typeof priceData.unit_amount === 'number' && typeof priceData.currency === 'string') {
      return { amount: priceData.unit_amount, currency: priceData.currency }
    }
  }

  // Creem / generic: { price, currency } — price may be a display string like "9.99"
  if (typeof info.currency === 'string') {
    let amount: number | undefined
    if (typeof info.price === 'number') {
      amount = info.price
    } else if (typeof info.price === 'string') {
      const parsed = parseFloat(info.price)
      if (!isNaN(parsed)) {
        amount = parsed
      }
    }
    if (amount !== undefined) {
      return { amount: Math.round(amount * 100), currency: info.currency }
    }
  }

  return null
}

export type InvoiceAction = 'view' | 'edit' | 'issue' | 'void' | 'markPaid' | 'downloadPdf'

const ACTION_RULES: Record<string, InvoiceAction[]> = {
  draft: ['view', 'edit', 'issue', 'void'],
  issued: ['view', 'void', 'markPaid', 'downloadPdf'],
  paid: ['view', 'downloadPdf'],
  overdue: ['view', 'void', 'markPaid', 'downloadPdf'],
  void: ['view'],
}

export function isExternalInvoice(provider: string | undefined): boolean {
  return !!provider && provider !== 'manual'
}

export function getProviderLabel(provider: string): string {
  switch (provider) {
    case 'manual':
      return m['billing.invoice_provider_manual']()
    case 'stripe':
      return 'Stripe'
    case 'creem':
      return 'Creem'
    default:
      return provider
  }
}

export function getViewInProviderUrl(invoice: {
  provider: string
  externalHostedUrl?: string | null
}): string | null {
  if (invoice.provider === 'manual') return null
  return invoice.externalHostedUrl ?? null
}

export function getAvailableActions(status: string, provider?: string): InvoiceAction[] {
  if (provider && provider !== 'manual') return ['view']
  return ACTION_RULES[status] ?? ['view']
}

/** "Net 30" → 30, "Due on Receipt" → 0; `undefined` when parsing fails. */
export function parsePaymentTermsDays(terms: string | null | undefined): number | undefined {
  if (!terms) return undefined
  const netMatch = /Net (\d+)/i.exec(terms)
  if (netMatch) return parseInt(netMatch[1], 10)
  if (/Due on Receipt/i.test(terms)) return 0
  return undefined
}

export function calculateLineSubtotal(quantity: string, unitPrice: string): number {
  const qty = parseFloat(quantity)
  const price = parseFloat(unitPrice)
  if (isNaN(qty) || qty <= 0 || isNaN(price)) return 0
  return Math.round(qty * price * 100)
}

interface ModifierInput {
  discountMode?: string | null
  discountValue?: string | null
  taxMode?: string | null
  taxValue?: string | null
  shippingMode?: string | null
  shippingValue?: string | null
}

interface CalculatedTotals {
  subtotal: number
  discountAmount: number
  taxAmount: number
  shippingAmount: number
  total: number
}

/** Gate refund sections: Creem never renders refund dimensions; others only on non-zero refunds. */
export function shouldRenderRefundDimension(provider: string, amountRefunded: number): boolean {
  return amountRefunded > 0 && (provider === 'stripe' || provider === 'manual')
}

/**
 * Detect cumulative refund exceeding invoice total. This is an abnormal state
 * that should only occur on the Stripe side (Manual creation rejects over-remaining).
 */
export function isRefundOverTotal(amountRefunded: number, total: number): boolean {
  return amountRefunded > total
}

/**
 * Source-aware color tokens: Manual and Stripe share the info token (the
 * palette has no second provider hue); unknown providers fall back to muted.
 */
export function getCreditNoteSourceColorClass(source: string): {
  badge: string
  bar: string
} {
  switch (source) {
    case 'manual':
      return {
        badge: 'bg-info/10 text-info border-info/20',
        bar: 'border-t-info',
      }
    case 'stripe':
      return {
        badge: 'bg-info/10 text-info border-info/20',
        bar: 'border-t-info',
      }
    default:
      return {
        badge: 'bg-muted text-muted-foreground border-border',
        bar: 'border-t-border',
      }
  }
}

/**
 * Format a refund summary pill such as "Refunded $50.00/$100.00".
 * The label is passed by callers (typically an i18n message factory) so this
 * helper stays pure and presentation-only.
 */
export function formatRefundSummaryPill(
  amountRefunded: number,
  total: number,
  currency: string,
  label: string
): string {
  return `${label} ${formatInvoiceAmount(amountRefunded, currency)}/${formatInvoiceAmount(total, currency)}`
}

export function calculateTotals(
  lineItems: Pick<InvoiceLineItemFormData, 'quantity' | 'unitPrice'>[],
  modifiers: ModifierInput
): CalculatedTotals {
  const {
    discountMode: dm,
    discountValue: dv,
    taxMode: tm,
    taxValue: tv,
    shippingMode: sm,
    shippingValue: sv,
  } = modifiers

  const subtotal = lineItems.reduce(
    (sum, item) => sum + calculateLineSubtotal(item.quantity, item.unitPrice),
    0
  )

  let discountAmount = 0
  if (dm && dv) {
    const parsed = parseFloat(dv)
    if (!isNaN(parsed) && parsed >= 0) {
      if (dm === 'fixed') {
        discountAmount = Math.round(parsed * 100)
      } else if (dm === 'percent') {
        discountAmount = Math.round((subtotal * parsed) / 100)
      }
    }
  }

  let taxAmount = 0
  const afterDiscount = subtotal - discountAmount
  if (tm && tv) {
    const parsed = parseFloat(tv)
    if (!isNaN(parsed) && parsed >= 0) {
      if (tm === 'fixed') {
        taxAmount = Math.round(parsed * 100)
      } else if (tm === 'percent') {
        taxAmount = Math.round((afterDiscount * parsed) / 100)
      }
    }
  }

  let shippingAmount = 0
  if (sm && sv) {
    const parsed = parseFloat(sv)
    if (!isNaN(parsed) && parsed >= 0) {
      shippingAmount = Math.round(parsed * 100)
    }
  }

  const total = Math.max(0, afterDiscount + taxAmount + shippingAmount)

  return { subtotal, discountAmount, taxAmount, shippingAmount, total }
}
