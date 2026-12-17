import { beforeEach, describe, expect, it, vi } from 'vitest'
import { render, screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import type { EntitlementMappingResponse } from '@/lib/api-generated'

const { hasPermission } = vi.hoisted(() => ({
  hasPermission: vi.fn((_permission: string) => true),
}))
vi.mock('@/hooks/use-permission', () => ({
  usePermission: () => ({ hasPermission }),
}))

// The page's Create Mapping button navigates via TanStack Router. Mock
// useNavigate + realm routing so the component renders without a router
// provider (mirrors the client-app-form-page test).
vi.mock('@tanstack/react-router', async () => {
  const actual =
    await vi.importActual<typeof import('@tanstack/react-router')>('@tanstack/react-router')
  return {
    ...actual,
    useNavigate: () => vi.fn(),
  }
})

vi.mock('@/lib/realm-routing', () => ({
  realmPath: (_ctx: unknown, path: string) => path,
  useResolvedRealmContext: () => ({ realmId: 'admin', mode: 'default' }),
}))

vi.mock('@/data/query-options', () => ({
  queryKeys: {
    entitlementMappings: (realmId: string) => ['entitlement-mappings', realmId, {}],
  },
  entitlementMappingsQueryOptions: (realmId: string) => ({
    queryKey: ['entitlement-mappings', realmId, {}],
    queryFn: async () => ({ items: [], total: 0 }),
    staleTime: Number.POSITIVE_INFINITY,
  }),
  paymentProvidersQueryOptions: (realmId: string) => ({
    queryKey: ['payment-providers', realmId],
    queryFn: async () => [{ platform: 'stripe' }, { platform: 'wechat' }],
  }),
  adminRolesQueryOptions: (realmId: string) => ({
    queryKey: ['roles', realmId],
    queryFn: async () => [{ id: 'role-1', name: 'Member' }],
  }),
  creditBucketsListQueryOptions: (realmId: string) => ({
    queryKey: ['credit-buckets', realmId],
    queryFn: async () => [
      {
        id: 'bucket-a',
        name: 'General',
        bucketKey: 'general',
        displayOrder: 0,
        enabled: true,
        coveredClientAppCount: 1,
        ruleReferenceCount: 1,
      },
      {
        id: 'bucket-b',
        name: 'Images',
        bucketKey: 'images',
        displayOrder: 1,
        enabled: true,
        coveredClientAppCount: 1,
        ruleReferenceCount: 1,
      },
    ],
  }),
}))

const { batchMutate, updateMutate } = vi.hoisted(() => ({
  batchMutate: vi.fn(),
  updateMutate: vi.fn(),
}))

vi.mock('@/data/entitlement-mapping-mutations', () => ({
  useBatchUpdateEntitlementMappings: () => ({ mutate: batchMutate, isPending: false }),
  useUpdateEntitlementMapping: () => ({ mutate: updateMutate, isPending: false }),
  useCreateEntitlementMapping: () => ({ mutate: vi.fn(), isPending: false }),
  isProtectedPriceError: () => false,
  extractActiveSubscriptions: () => null,
}))

vi.mock('@/components/billing/provider-sync-button', () => ({
  ProviderSyncButton: () => <div data-testid="provider-sync-button" />,
}))

vi.mock('@/components/shared/role-selector', () => ({
  RoleSelector: () => <div data-testid="role-selector" />,
}))

import { productIssues } from '../product-readiness'
import { EntitlementMappingsPage } from '../entitlement-mappings-page'

const mapping: EntitlementMappingResponse = {
  id: 'mapping-1',
  createdAt: '2026-01-01T00:00:00Z',
  updatedAt: '2026-01-01T00:00:00Z',
  paymentProvider: 'stripe',
  externalProductId: 'prod-1',
  externalPriceId: 'price-1',
  entitlementKey: 'pro',
  enabled: true,
  billingType: 'recurring',
  billingPeriod: 'month',
  grantedRoleIds: [],
  pointRules: [
    {
      id: 'rule-1',
      bucketId: 'bucket-a',
      triggerSources: ['subscription_initial', 'subscription_renewal'],
      grantMode: 'fixed',
      pointsAmount: 100,
      validityDays: 30,
      enabled: true,
      displayOrder: 0,
    },
    {
      id: 'rule-2',
      bucketId: 'bucket-b',
      triggerSources: ['subscription_initial'],
      grantMode: 'quota',
      quotaWindows: [{ key: 'hour', windowSeconds: 3600, limit: 20 }],
      enabled: true,
      displayOrder: 1,
    },
  ],
}

function renderPage(
  mappingOverride?: EntitlementMappingResponse | null,
  other?: EntitlementMappingResponse
) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  client.setQueryData(['entitlement-mappings', 'realm-1', {}], {
    items: mappingOverride === null ? [] : [mappingOverride ?? mapping, ...(other ? [other] : [])],
    total: 1,
  })
  return render(
    <QueryClientProvider client={client}>
      <EntitlementMappingsPage realmId="realm-1" initialMappingId={other?.id} />
    </QueryClientProvider>
  )
}

// WeChat rows price by hand (no hosted catalog to sync from): the stored
// manual price lives in the same provider_product_info JSONB keys sync writes.
const wechatMapping: EntitlementMappingResponse = {
  ...mapping,
  id: 'mapping-wechat',
  paymentProvider: 'wechat',
  externalProductId: 'wx_prod_1',
  externalPriceId: null,
  entitlementKey: 'wechat-pro',
  billingType: 'non_renewing',
  billingPeriod: null,
  serviceDurationDays: 30,
  providerProductInfo: { price: 1990, currency: 'CNY', name: 'wechat-pro' },
  pointRules: [],
}

describe('EntitlementMappingsPage distribution rules', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    hasPermission.mockReturnValue(true)
  })

  it.each(['points.manage', 'billing.manage'])(
    'hides sync without %s even on first setup',
    async (missing) => {
      hasPermission.mockImplementation((permission) => permission !== missing)
      renderPage(null)
      expect(await screen.findByTestId('entitlement-mappings-empty-state')).toBeInTheDocument()
      expect(screen.queryByTestId('provider-sync-button')).not.toBeInTheDocument()
      expect(screen.queryByTestId('empty-sync-button')).not.toBeInTheDocument()
    }
  )

  it('offers only the real provider sync control on first setup', async () => {
    renderPage(null)
    expect(await screen.findByTestId('provider-sync-button')).toBeInTheDocument()
    expect(screen.queryByTestId('empty-sync-button')).not.toBeInTheDocument()
  })

  it('opens the newly created product and keeps edits isolated when switching products', async () => {
    const user = userEvent.setup()
    renderPage(mapping, wechatMapping)
    await user.click(await screen.findByTestId('price-enabled-toggle-mapping-wechat'))
    const search = screen.getByRole('searchbox')
    await user.type(search, 'stripe')
    expect(screen.queryByTestId('mapping-product-row-wx_prod_1')).toBeNull()
    await user.click(screen.getByTestId('mapping-product-row-prod-1'))
    expect(screen.getByTestId('save-mapping-button')).toBeDisabled()
    await user.clear(search)
    await user.click(screen.getByTestId('mapping-product-row-wx_prod_1'))
    expect(screen.getByTestId('price-enabled-toggle-mapping-wechat')).toHaveAttribute(
      'aria-checked',
      'false'
    )
    await user.click(screen.getByTestId('save-mapping-button'))
    expect(batchMutate.mock.calls[0][0].updates).toEqual([
      { mappingId: 'mapping-wechat', enabled: false },
    ])
  })

  it('previews grants by account and trigger and drops disabled grants before saving', async () => {
    const user = userEvent.setup()
    renderPage({ ...mapping, grantedRoleIds: ['role-1'] })
    const preview = await screen.findByTestId('catalog-preview-mapping-1')
    await user.click(screen.getByText('Preview price and benefits'))
    await waitFor(() => expect(preview).toHaveTextContent('General'))
    expect(preview).toHaveTextContent('Member')
    expect(preview).toHaveTextContent('100 points')
    expect(preview).toHaveTextContent('20 / 3600s')
    await user.click(screen.getByTestId('point-rule-remove-rule-1'))
    expect(preview).not.toHaveTextContent('100 points')
    expect(preview).toHaveTextContent('20 / 3600s')
    expect(batchMutate).not.toHaveBeenCalled()
  })

  it('allows a billing-only admin to change availability without rewriting grants', async () => {
    hasPermission.mockImplementation((permission) => permission === 'billing.manage')
    renderPage({ ...mapping, grantedRoleIds: ['role-1'] })
    const user = userEvent.setup()
    await user.click(await screen.findByTestId('price-enabled-toggle-price-1'))
    await user.click(screen.getByTestId('save-mapping-button'))
    expect(batchMutate.mock.calls[0][0].updates).toEqual([
      { mappingId: 'mapping-1', enabled: false },
    ])
  })

  it('flags a missing Stripe price but accepts a free price without automatic grants', async () => {
    expect(productIssues(mapping)).toHaveLength(1)
    renderPage({ ...mapping, pointRules: [], providerProductInfo: { price: 0, currency: 'usd' } })
    expect(await screen.findByText('Setup complete')).toBeInTheDocument()
    expect(screen.getByTestId('catalog-preview-mapping-1')).toHaveTextContent('No automatic role')
  })

  it('checks the specific provider and only requires a stored price for the relevant channels', () => {
    const apple = { ...mapping, paymentProvider: 'apple' }
    expect(productIssues(apple, new Set(['stripe']))).toHaveLength(1)
    expect(productIssues(apple, new Set(['apple']))).toEqual([])
    expect(productIssues({ ...wechatMapping, serviceDurationDays: 0 })).toHaveLength(1)
    expect(
      productIssues({ ...wechatMapping, providerProductInfo: { price: 0, currency: 'CNY' } })
    ).toHaveLength(1)
    expect(
      productIssues({ ...wechatMapping, billingType: 'recurring', billingPeriod: 'month' })
    ).toHaveLength(1)
  })

  it('renders each fixed and quota rule without collapsing them into one amount', async () => {
    renderPage()
    expect(await screen.findByTestId('point-rule-rule-1')).toBeInTheDocument()
    expect(screen.getByTestId('point-rule-rule-2')).toBeInTheDocument()
    expect(screen.getAllByTestId('point-rule-trigger-subscription_initial')).toHaveLength(2)
    expect(screen.getByTestId('point-rule-quota-rule-2-editor')).toBeInTheDocument()
  })

  it('turns removal of a persisted rule into an explicit disabled upsert', async () => {
    const user = userEvent.setup()
    renderPage()

    await user.click(await screen.findByTestId('point-rule-remove-rule-1'))
    await user.click(screen.getByTestId('save-mapping-button'))

    expect(batchMutate).toHaveBeenCalledOnce()
    const request = batchMutate.mock.calls[0]?.[0]
    expect(request.updates[0].pointRules).toEqual(
      expect.arrayContaining([expect.objectContaining({ id: 'rule-1', enabled: false })])
    )
    expect(request.updates[0]).not.toHaveProperty('pointsPerPeriod')
    expect(request.updates[0]).not.toHaveProperty('bucketId')
  })
})

describe('EntitlementMappingsPage header tooltip', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    hasPermission.mockReturnValue(true)
  })

  // "Entitlement" is billing-domain jargon; the header must let an admin who
  // has never worked with Stripe/RevenueCat learn what the term means here.
  it('defines what an entitlement is next to the page title', async () => {
    const user = userEvent.setup()
    renderPage()

    await user.hover(screen.getByTestId('page-header-title-tooltip'))
    expect(await screen.findByTestId('page-header-title-tooltip-content')).toHaveTextContent(
      /An entitlement is the benefit a user unlocks/
    )
  })
})

describe('EntitlementMappingsPage WeChat manual price', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    hasPermission.mockReturnValue(true)
  })

  it('edits the stored price in major units and PUTs integer minor units on blur', async () => {
    const user = userEvent.setup()
    renderPage(wechatMapping)

    const priceInput = await screen.findByTestId('price-manual-price-mapping-wechat')
    expect(priceInput).toHaveValue('19.90')

    await user.clear(priceInput)
    await user.type(priceInput, '29.9')
    await user.tab()

    expect(updateMutate).toHaveBeenCalledWith({ price: 2990 })
  })

  it('PUTs the currency when it changes on blur', async () => {
    const user = userEvent.setup()
    renderPage(wechatMapping)

    const currencyInput = await screen.findByTestId('price-manual-currency-mapping-wechat')
    expect(currencyInput).toHaveValue('CNY')

    await user.clear(currencyInput)
    await user.type(currencyInput, 'USD')
    await user.tab()

    expect(updateMutate).toHaveBeenCalledWith({ currency: 'USD' })
  })

  it('does not fire a price PUT when the value is unchanged or invalid', async () => {
    const user = userEvent.setup()
    renderPage(wechatMapping)

    const priceInput = await screen.findByTestId('price-manual-price-mapping-wechat')
    // Unchanged value on blur → no request.
    await user.click(priceInput)
    await user.tab()
    expect(updateMutate).not.toHaveBeenCalled()

    // Malformed input on blur → no request (the editor keeps the text; the
    // stored value is untouched until a valid price replaces it).
    await user.clear(priceInput)
    await user.type(priceInput, 'abc')
    await user.tab()
    expect(updateMutate).not.toHaveBeenCalled()
  })
})
