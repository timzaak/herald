/**
 * @vitest-environment jsdom
 */

import { describe, it, expect, vi, beforeEach } from 'vitest'
import { render, screen, waitFor, fireEvent } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { http, HttpResponse } from 'msw'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { InvoiceFormPage } from '../invoice-form-page'
import type { InvoiceDetailResponse } from '@/lib/api-generated'
import { server } from '@/test/mocks/server'
import { formatInvoiceAmount } from '@/lib/invoice-utils'

const fmtCNY = (cents: number) => formatInvoiceAmount(cents, 'CNY')

const mockNavigate = vi.fn()

vi.mock('@tanstack/react-router', () => ({
  useNavigate: () => mockNavigate,
}))

const REALM_ID = 'test-realm'
const BASE_URL = 'http://localhost:3000'

function createTestQueryClient() {
  return new QueryClient({
    defaultOptions: {
      queries: { retry: false, gcTime: 0 },
      mutations: { retry: false },
    },
  })
}

function renderWithProviders(ui: React.ReactElement, queryClient?: QueryClient) {
  const qc = queryClient ?? createTestQueryClient()
  return render(<QueryClientProvider client={qc}>{ui}</QueryClientProvider>)
}

function makeInvoiceDetail(overrides: Partial<InvoiceDetailResponse> = {}): InvoiceDetailResponse {
  return {
    id: 'inv-1',
    invoiceNumber: 'INV-001',
    accountId: 'acc-1',
    applicantUserId: null,
    billingName: 'Test Buyer',
    billingEmail: 'buyer@test.com',
    billingAddress: '123 Buyer St',
    billingPhone: '111-222-3333',
    billingTaxId: 'TAX123',
    sellerName: 'Test Seller',
    sellerEmail: 'seller@test.com',
    sellerAddress: '456 Seller Ave',
    sellerPhone: '444-555-6666',
    sellerTaxId: 'TAX456',
    currency: 'CNY',
    source: 'admin_manual',
    status: 'draft',
    subtotal: 10000,
    discountAmount: 0,
    discountMode: null,
    discountValue: null,
    taxAmount: 0,
    taxMode: null,
    taxValue: null,
    shippingAmount: 0,
    shippingMode: null,
    shippingValue: null,
    total: 10000,
    dueDate: '2025-07-01T00:00:00Z',
    paymentTerms: 'Net 30',
    notes: 'Test notes',
    createdAt: '2025-05-01T00:00:00Z',
    updatedAt: '2025-05-01T00:00:00Z',
    lineItems: [
      {
        id: 'li-1',
        invoiceId: 'inv-1',
        name: 'Service A',
        description: 'Service description',
        quantity: '2',
        unitPrice: 5000,
        subtotal: 10000,
        sortOrder: 0,
      },
    ],
    history: [],
    subscriptionId: null,
    paymentAttemptId: null,
    issueDate: null,
    issuedAt: null,
    paidAt: null,
    voidReason: null,
    voidedAt: null,
    realmId: REALM_ID,
    ...overrides,
  }
}

function sellerConfigHandler(
  config: {
    sellerName: string
    sellerEmail?: string
    sellerAddress?: string
    sellerPhone?: string
    sellerTaxId?: string
  } | null = {
    sellerName: 'Default Seller Corp',
    sellerEmail: 'seller@default.com',
    sellerAddress: '789 Default Blvd',
    sellerPhone: '999-888-7777',
    sellerTaxId: 'TAX999',
  }
) {
  return http.get(`${BASE_URL}/api/bill/invoice-seller-config`, () => {
    if (config === null) {
      return HttpResponse.json({ message: 'Not found' }, { status: 404 })
    }
    return HttpResponse.json({
      sellerName: config.sellerName,
      sellerEmail: config.sellerEmail ?? null,
      sellerAddress: config.sellerAddress ?? '',
      sellerPhone: config.sellerPhone ?? null,
      sellerTaxId: config.sellerTaxId ?? '',
      createdAt: '2025-01-01T00:00:00Z',
      updatedAt: '2025-01-01T00:00:00Z',
    })
  })
}

function createInvoiceHandler() {
  return http.post(`${BASE_URL}/api/bill/invoices`, async () => {
    return HttpResponse.json(makeInvoiceDetail(), { status: 201 })
  })
}

function updateInvoiceHandler(invoiceId: string = 'inv-1') {
  return http.patch(`${BASE_URL}/api/bill/invoices/${invoiceId}`, async () => {
    return HttpResponse.json(makeInvoiceDetail())
  })
}

function defaultCreateProps() {
  return {
    mode: 'create' as const,
    realmId: REALM_ID,
  }
}

function defaultEditProps(invoice?: InvoiceDetailResponse) {
  return {
    mode: 'edit' as const,
    realmId: REALM_ID,
    invoice: invoice ?? makeInvoiceDetail(),
  }
}

describe('InvoiceFormPage', () => {
  beforeEach(() => {
    server.use(sellerConfigHandler(), createInvoiceHandler(), updateInvoiceHandler())
  })

  describe('line item management', () => {
    it('adds a new line item row when clicking "+ Add Line Item"', async () => {
      const user = userEvent.setup()
      renderWithProviders(<InvoiceFormPage {...defaultCreateProps()} />)

      await waitFor(() => {
        expect(screen.getByText('Create Invoice')).toBeInTheDocument()
      })

      expect(screen.getByTestId('invoice-line-item-name-0')).toBeInTheDocument()
      expect(screen.queryByTestId('invoice-line-item-name-1')).not.toBeInTheDocument()

      await user.click(screen.getByTestId('invoice-add-line-item'))

      expect(screen.getByTestId('invoice-line-item-name-0')).toBeInTheDocument()
      expect(screen.getByTestId('invoice-line-item-name-1')).toBeInTheDocument()
      expect(screen.getByTestId('invoice-line-item-quantity-1')).toHaveValue('1')
    })

    it('removes a line item row when clicking remove button', async () => {
      const user = userEvent.setup()
      renderWithProviders(<InvoiceFormPage {...defaultCreateProps()} />)

      await waitFor(() => {
        expect(screen.getByText('Create Invoice')).toBeInTheDocument()
      })

      await user.click(screen.getByTestId('invoice-add-line-item'))
      expect(screen.getByTestId('invoice-line-item-name-1')).toBeInTheDocument()

      await user.click(screen.getByTestId('invoice-line-item-remove-0'))

      expect(screen.queryByTestId('invoice-line-item-name-1')).not.toBeInTheDocument()
    })

    it('does not allow removing the last remaining line item', async () => {
      const user = userEvent.setup()
      renderWithProviders(<InvoiceFormPage {...defaultCreateProps()} />)

      await waitFor(() => {
        expect(screen.getByText('Create Invoice')).toBeInTheDocument()
      })

      const removeButton = screen.getByTestId('invoice-line-item-remove-0')
      expect(removeButton).toBeDisabled()
    })
  })

  describe('amount calculations', () => {
    it('shows correct subtotal: qty=2, unitPrice=50 => subtotal ¥100.00', async () => {
      const user = userEvent.setup()
      renderWithProviders(<InvoiceFormPage {...defaultCreateProps()} />)

      await waitFor(() => {
        expect(screen.getByText('Create Invoice')).toBeInTheDocument()
      })

      await waitFor(() => {
        expect(screen.getByTestId('invoice-seller-name')).toHaveValue('Default Seller Corp')
      })

      const qtyInput = screen.getByTestId('invoice-line-item-quantity-0')
      const priceInput = screen.getByTestId('invoice-line-item-unit-price-0')

      await user.clear(qtyInput)
      await user.type(qtyInput, '2')
      await user.clear(priceInput)
      await user.type(priceInput, '50')

      await waitFor(() => {
        expect(screen.getByTestId('invoice-totals-subtotal')).toHaveTextContent(fmtCNY(10000))
      })
    })

    it('calculates discount: edit mode invoice with discountMode=percent, discountValue=10 => discount shown', async () => {
      const invoice = makeInvoiceDetail({
        subtotal: 9900,
        discountMode: 'percent',
        discountValue: '10',
        discountAmount: 990,
        taxMode: null,
        taxValue: null,
        taxAmount: 0,
        shippingMode: null,
        shippingValue: null,
        shippingAmount: 0,
        total: 8910,
        lineItems: [
          {
            id: 'li-1',
            invoiceId: 'inv-1',
            name: 'Service A',
            description: null,
            quantity: '1',
            unitPrice: 9900,
            subtotal: 9900,
            sortOrder: 0,
          },
        ],
      })
      renderWithProviders(<InvoiceFormPage {...defaultEditProps(invoice)} />)

      await waitFor(() => {
        expect(screen.getByText('Edit Invoice')).toBeInTheDocument()
      })

      expect(screen.getByTestId('invoice-totals-subtotal')).toHaveTextContent(fmtCNY(9900))

      await waitFor(() => {
        expect(screen.getByTestId('invoice-totals-discount')).toHaveTextContent(`-${fmtCNY(990)}`)
      })

      expect(screen.getByTestId('invoice-discount-value')).not.toBeDisabled()
    })

    it('calculates tax: edit mode invoice with taxMode=percent, taxValue=6 => tax shown', async () => {
      const invoice = makeInvoiceDetail({
        subtotal: 9900,
        discountMode: null,
        discountValue: null,
        discountAmount: 0,
        taxMode: 'percent',
        taxValue: '6',
        taxAmount: 594,
        shippingMode: null,
        shippingValue: null,
        shippingAmount: 0,
        total: 10494,
        lineItems: [
          {
            id: 'li-1',
            invoiceId: 'inv-1',
            name: 'Service A',
            description: null,
            quantity: '1',
            unitPrice: 9900,
            subtotal: 9900,
            sortOrder: 0,
          },
        ],
      })
      renderWithProviders(<InvoiceFormPage {...defaultEditProps(invoice)} />)

      await waitFor(() => {
        expect(screen.getByText('Edit Invoice')).toBeInTheDocument()
      })

      expect(screen.getByTestId('invoice-totals-subtotal')).toHaveTextContent(fmtCNY(9900))

      await waitFor(() => {
        expect(screen.getByTestId('invoice-totals-tax')).toHaveTextContent(`+${fmtCNY(594)}`)
      })
    })

    it('calculates total: subtotal - discount + tax + shipping = total displayed correctly', async () => {
      const invoice = makeInvoiceDetail({
        subtotal: 10000,
        discountMode: 'percent',
        discountValue: '10',
        discountAmount: 1000,
        taxMode: 'percent',
        taxValue: '5',
        taxAmount: 450,
        shippingMode: 'fixed',
        shippingValue: '3',
        shippingAmount: 300,
        total: 9750,
        lineItems: [
          {
            id: 'li-1',
            invoiceId: 'inv-1',
            name: 'Service A',
            description: null,
            quantity: '1',
            unitPrice: 10000,
            subtotal: 10000,
            sortOrder: 0,
          },
        ],
      })
      renderWithProviders(<InvoiceFormPage {...defaultEditProps(invoice)} />)

      await waitFor(() => {
        expect(screen.getByText('Edit Invoice')).toBeInTheDocument()
      })

      await waitFor(() => {
        expect(screen.getByTestId('invoice-totals-subtotal')).toHaveTextContent(fmtCNY(10000))
      })
      expect(screen.getByTestId('invoice-totals-discount')).toHaveTextContent(`-${fmtCNY(1000)}`)
      expect(screen.getByTestId('invoice-totals-tax')).toHaveTextContent(`+${fmtCNY(450)}`)
      expect(screen.getByTestId('invoice-totals-shipping')).toHaveTextContent(`+${fmtCNY(300)}`)
      expect(screen.getByTestId('invoice-totals-total')).toHaveTextContent(fmtCNY(9750))
    })
  })

  describe('validation', () => {
    it('shows error when submitting with empty billingName', async () => {
      vi.setConfig({ testTimeout: 15000 })
      const user = userEvent.setup()
      renderWithProviders(<InvoiceFormPage {...defaultCreateProps()} />)

      await waitFor(() => {
        expect(screen.getByText('Create Invoice')).toBeInTheDocument()
      })

      await waitFor(() => {
        expect(screen.getByTestId('invoice-seller-name')).toHaveValue('Default Seller Corp')
      })

      await user.type(screen.getByTestId('invoice-account-id'), 'acc-1')

      await user.type(screen.getByTestId('invoice-billing-tax-id'), 'TAX123')

      fireEvent.change(screen.getByTestId('invoice-due-date'), { target: { value: '2025-07-01' } })

      await user.type(screen.getByTestId('invoice-line-item-name-0'), 'Item A')
      await user.clear(screen.getByTestId('invoice-line-item-quantity-0'))
      await user.type(screen.getByTestId('invoice-line-item-quantity-0'), '1')
      await user.clear(screen.getByTestId('invoice-line-item-unit-price-0'))
      await user.type(screen.getByTestId('invoice-line-item-unit-price-0'), '100')

      const billingNameInput = screen.getByTestId('invoice-billing-name')
      await user.clear(billingNameInput)

      await user.click(screen.getByTestId('invoice-form-submit-button'))

      await waitFor(() => {
        const errorElements = screen.getAllByText(/billing name is required/i)
        expect(errorElements.length).toBeGreaterThan(0)
      })
    })

    it('shows error when submitting with no line items (empty item name)', async () => {
      const user = userEvent.setup()
      renderWithProviders(<InvoiceFormPage {...defaultCreateProps()} />)

      await waitFor(() => {
        expect(screen.getByText('Create Invoice')).toBeInTheDocument()
      })

      await waitFor(() => {
        expect(screen.getByTestId('invoice-seller-name')).toHaveValue('Default Seller Corp')
      })

      await user.type(screen.getByTestId('invoice-account-id'), 'acc-1')
      await user.type(screen.getByTestId('invoice-billing-name'), 'Buyer Name')
      await user.type(screen.getByTestId('invoice-billing-tax-id'), 'TAX123')
      fireEvent.change(screen.getByTestId('invoice-due-date'), { target: { value: '2025-07-01' } })

      await user.click(screen.getByTestId('invoice-form-submit-button'))

      await waitFor(() => {
        const errorElements = screen.getAllByText(/item name is required/i)
        expect(errorElements.length).toBeGreaterThan(0)
      })
    })
  })

  describe('successful submit', () => {
    it('calls create mutation with correct payload on valid form submit', async () => {
      let capturedBody: unknown = null
      server.use(
        sellerConfigHandler(),
        http.post(`${BASE_URL}/api/bill/invoices`, async ({ request }) => {
          capturedBody = await request.json()
          return HttpResponse.json(makeInvoiceDetail(), { status: 201 })
        })
      )

      const user = userEvent.setup()
      renderWithProviders(<InvoiceFormPage {...defaultCreateProps()} />)

      await waitFor(() => {
        expect(screen.getByText('Create Invoice')).toBeInTheDocument()
      })

      await waitFor(() => {
        const sellerNameInput = screen.getByTestId('invoice-seller-name') as HTMLInputElement
        expect(sellerNameInput.value).toBe('Default Seller Corp')
      })

      await user.type(screen.getByTestId('invoice-account-id'), 'acc-test-1')
      await user.type(screen.getByTestId('invoice-billing-name'), 'Acme Corp')

      await user.type(screen.getByTestId('invoice-billing-tax-id'), 'TAX123456')

      await user.type(screen.getByTestId('invoice-billing-address'), '123 Billing St')

      const sellerNameInput = screen.getByTestId('invoice-seller-name')
      if (sellerNameInput.getAttribute('value') === '') {
        await user.type(sellerNameInput, 'Seller Corp')
      }

      await user.type(screen.getByTestId('invoice-line-item-name-0'), 'Consulting')
      await user.clear(screen.getByTestId('invoice-line-item-quantity-0'))
      await user.type(screen.getByTestId('invoice-line-item-quantity-0'), '10')
      await user.clear(screen.getByTestId('invoice-line-item-unit-price-0'))
      await user.type(screen.getByTestId('invoice-line-item-unit-price-0'), '50')

      // fireEvent: jsdom lacks full support for type="date" input events.
      fireEvent.change(screen.getByTestId('invoice-due-date'), { target: { value: '2025-08-01' } })

      await user.click(screen.getByTestId('invoice-form-submit-button'))

      await waitFor(
        () => {
          expect(capturedBody).not.toBeNull()
        },
        { timeout: 5000 }
      )

      const body = capturedBody as Record<string, unknown>
      expect(body.accountId).toBe('acc-test-1')
      expect(body.billingName).toBe('Acme Corp')
      expect(body.dueDate).toBe('2025-08-01')

      const lineItems = body.lineItems as Array<Record<string, unknown>>
      expect(lineItems).toHaveLength(1)
      expect(lineItems[0].name).toBe('Consulting')
      expect(lineItems[0].quantity).toBe('10')
      expect(lineItems[0].unitPrice).toBe(5000)

      expect(mockNavigate).toHaveBeenCalledWith({
        to: '/$realmId/manage/billing/invoices',
        params: { realmId: REALM_ID },
      })
    }, 15000)

    it('calls update mutation in edit mode on valid form submit', async () => {
      let capturedBody: unknown = null
      const invoiceId = 'inv-edit-1'
      server.use(
        http.patch(`${BASE_URL}/api/bill/invoices/${invoiceId}`, async ({ request }) => {
          capturedBody = await request.json()
          return HttpResponse.json(makeInvoiceDetail({ id: invoiceId }))
        })
      )

      const user = userEvent.setup()
      const invoice = makeInvoiceDetail({ id: invoiceId })

      renderWithProviders(<InvoiceFormPage mode="edit" realmId={REALM_ID} invoice={invoice} />)

      await waitFor(() => {
        expect(screen.getByText('Edit Invoice')).toBeInTheDocument()
      })

      const billingNameInput = screen.getByTestId('invoice-billing-name')
      await user.clear(billingNameInput)
      await user.type(billingNameInput, 'Updated Buyer')

      await user.click(screen.getByTestId('invoice-form-submit-button'))

      await waitFor(
        () => {
          expect(capturedBody).not.toBeNull()
        },
        { timeout: 5000 }
      )

      const body = capturedBody as Record<string, unknown>
      expect(body.billingName).toBe('Updated Buyer')
      expect(body).not.toHaveProperty('accountId')

      expect(mockNavigate).toHaveBeenCalledWith({
        to: '/$realmId/manage/billing/invoices',
        params: { realmId: REALM_ID },
      })
    })
  })
})
