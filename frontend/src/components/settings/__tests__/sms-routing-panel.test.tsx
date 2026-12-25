import { describe, it, expect, vi, beforeEach } from 'vitest'
import { screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { SmsRoutingPanel } from '../sms-routing-panel'
import { renderWithProviders } from '@/test/utils/render'
import type { SmsRoutingConfigResponse } from '@/lib/api-generated'

// Multi-channel region routing panel contracts (US-SP-005 / US-SP-006): explicit-save
// drafts (a server 400 keeps the draft for correction), region overlap rejected
// client-side BEFORE any request, blank secret on a stored channel means "keep",
// clearing back to legacy mode needs confirmation and calls DELETE, view-only
// admins get no functional write surface.

const mockUpsert = vi.fn()
const mockDelete = vi.fn()

vi.mock('@/lib/api-generated', () => ({
  upsertSmsRoutingConfig: (...args: unknown[]) => mockUpsert(...args),
  deleteSmsRoutingConfig: (...args: unknown[]) => mockDelete(...args),
}))

vi.mock('sonner', () => ({
  toast: { success: vi.fn(), error: vi.fn() },
}))

let mockRoutingData: SmsRoutingConfigResponse | 'error' | 'loading' = {
  mode: 'legacy',
  channels: [],
  routes: [],
}

let queryFnCalls = 0

vi.mock('@/data/query-options', () => ({
  smsRoutingQueryOptions: (realmId: string) => ({
    queryKey: ['sms-routing', realmId],
    retry: false,
    queryFn: async () => {
      queryFnCalls += 1
      if (mockRoutingData === 'error') throw new Error('boom')
      if (mockRoutingData === 'loading') return new Promise(() => {})
      return mockRoutingData
    },
  }),
  queryKeys: {
    smsRouting: (realmId: string) => ['sms-routing', realmId],
    smsStatus: (realmId: string) => ['sms-status', realmId],
    userPhoneStatus: () => ['user-phone-status'],
  },
}))

const existingChannel = {
  id: 'aliyun-main',
  name: 'Aliyun Main',
  provider: 'aliyun',
  aliyunAccessKeyId: 'LTAI-1',
  aliyunSignName: 'Herald',
  hasSecret: true,
  defaultLocale: 'en',
  defaultTemplateId: 'SMS_1',
  templates: { 'zh-CN': 'SMS_2' },
}

function renderPanel(overrides?: {
  canManage?: boolean
  smsStatus?: {
    mode: string
    channelCount: number
    routeCount: number
    allowedRegions: string[]
  } | null
  phoneLoginEnabled?: boolean
}) {
  const view = renderWithProviders(
    <SmsRoutingPanel
      realmId="test-realm"
      canManage={overrides?.canManage ?? true}
      smsStatus={
        overrides?.smsStatus === undefined
          ? { mode: 'legacy', channelCount: 0, routeCount: 0, allowedRegions: [] }
          : overrides?.smsStatus
      }
      phoneLoginEnabled={overrides?.phoneLoginEnabled ?? false}
    />
  )
  return view
}

async function addFilledChannelAndRoute(user: ReturnType<typeof userEvent.setup>) {
  await user.click(screen.getByTestId('sms-routing-add-channel-button'))
  await user.type(screen.getByTestId('sms-routing-channel-0-id-input'), 'aliyun-main')
  await user.type(screen.getByTestId('sms-routing-channel-0-name-input'), 'Aliyun Main')
  await user.type(screen.getByTestId('sms-routing-channel-0-aliyun-access-key-id-input'), 'LTAI-1')
  await user.type(screen.getByTestId('sms-routing-channel-0-aliyun-sign-name-input'), 'Herald')
  await user.type(screen.getByTestId('sms-routing-channel-0-default-template-input'), 'SMS_1')

  await user.click(screen.getByTestId('sms-routing-add-route-button'))
  await user.type(screen.getByTestId('sms-routing-route-0-name-input'), 'CN route')
  await user.type(screen.getByTestId('sms-routing-route-0-regions-input'), 'CN')
}

describe('SmsRoutingPanel', () => {
  const user = userEvent.setup({ delay: null })

  beforeEach(() => {
    vi.clearAllMocks()
    queryFnCalls = 0
    mockRoutingData = { mode: 'legacy', channels: [], routes: [] }
    mockUpsert.mockResolvedValue({ data: undefined, error: undefined })
    mockDelete.mockResolvedValue({ data: undefined, error: undefined })
  })

  it('shows the loading state while the routing query is in flight', () => {
    mockRoutingData = 'loading'
    renderPanel()
    expect(screen.getByTestId('sms-routing-loading')).toBeInTheDocument()
  })

  it('shows the error state with a working retry after a failed load', async () => {
    mockRoutingData = 'error'
    renderPanel()
    expect(await screen.findByTestId('sms-routing-error')).toBeInTheDocument()

    mockRoutingData = { mode: 'legacy', channels: [], routes: [] }
    await user.click(screen.getByTestId('sms-routing-retry'))
    expect(await screen.findByTestId('sms-routing-save-button')).toBeInTheDocument()
  })

  it('shows the whitelist notice and blocks save on cross-route region overlap before any request', async () => {
    renderPanel()
    await screen.findByTestId('sms-routing-whitelist-notice')

    expect(screen.getByTestId('sms-routing-whitelist-notice')).toBeInTheDocument()

    await addFilledChannelAndRoute(user)
    await user.click(screen.getByTestId('sms-routing-add-route-button'))
    await user.type(screen.getByTestId('sms-routing-route-1-name-input'), 'US route')
    await user.type(screen.getByTestId('sms-routing-route-1-regions-input'), 'CN, US')

    expect(screen.getByTestId('sms-routing-overlap-error')).toHaveTextContent('CN')
    // Save is disabled — no request may carry a conflicting matrix.
    expect(screen.getByTestId('sms-routing-save-button')).toBeDisabled()
    expect(mockUpsert).not.toHaveBeenCalled()
  })

  it('saves a complete channel+route matrix, keeps a stored secret when blank, and invalidates routing surfaces', async () => {
    mockRoutingData = {
      mode: 'routed',
      channels: [existingChannel],
      routes: [{ id: 'r-1', name: 'CN route', channelId: 'aliyun-main', regions: ['CN'] }],
    }
    renderPanel({
      smsStatus: { mode: 'routed', channelCount: 1, routeCount: 1, allowedRegions: ['CN'] },
    })
    await screen.findByTestId('sms-routing-channel-0-has-secret-badge')

    expect(screen.getByTestId('sms-routing-channel-0-has-secret-badge')).toBeInTheDocument()
    await user.click(screen.getByTestId('sms-routing-save-button'))

    await waitFor(() => {
      expect(mockUpsert).toHaveBeenCalledTimes(1)
    })
    const body = mockUpsert.mock.calls[0][0].body
    expect(body.channels[0]).toMatchObject({ id: 'aliyun-main', provider: 'aliyun' })
    expect(body.channels[0].secret).toBeUndefined()
    expect(body.channels[0].templates).toEqual({ 'zh-CN': 'SMS_2' })
    expect(body.routes[0]).toMatchObject({
      id: 'r-1',
      channelId: 'aliyun-main',
      regions: ['CN'],
    })
    await waitFor(() => {
      expect(queryFnCalls).toBeGreaterThanOrEqual(2)
    })
  })

  it('submits a typed secret for a fresh channel and flags duplicate template languages inline', async () => {
    renderPanel()
    await screen.findByTestId('sms-routing-add-channel-button')

    await addFilledChannelAndRoute(user)
    await user.type(screen.getByTestId('sms-routing-channel-0-secret-input'), 'fresh-secret')
    await user.click(screen.getByTestId('sms-routing-channel-0-add-template-button'))
    await user.type(screen.getByTestId('sms-routing-channel-0-template-0-locale-input'), 'zh-CN')
    await user.type(screen.getByTestId('sms-routing-channel-0-template-0-id-input'), 'SMS_2')
    await user.click(screen.getByTestId('sms-routing-channel-0-add-template-button'))
    await user.type(screen.getByTestId('sms-routing-channel-0-template-1-locale-input'), 'zh-cn')
    await user.type(screen.getByTestId('sms-routing-channel-0-template-1-id-input'), 'SMS_3')

    expect(screen.getByTestId('sms-routing-channel-0-duplicate-locale-error')).toBeInTheDocument()
    expect(screen.getByTestId('sms-routing-save-button')).toBeDisabled()

    await user.click(screen.getByTestId('sms-routing-channel-0-template-1-remove-button'))
    await user.click(screen.getByTestId('sms-routing-save-button'))
    await waitFor(() => {
      expect(mockUpsert).toHaveBeenCalledTimes(1)
    })
    expect(mockUpsert.mock.calls[0][0].body.channels[0].secret).toBe('fresh-secret')
    expect(mockUpsert.mock.calls[0][0].body.channels[0].templates).toEqual({ 'zh-CN': 'SMS_2' })
  })

  it('renders a server 400 on save without losing the draft', async () => {
    mockUpsert.mockResolvedValue({
      data: undefined,
      error: { status: 400, code: 'region_unknown', message: 'unknown region code' },
    })

    renderPanel()
    await screen.findByTestId('sms-routing-add-channel-button')
    await addFilledChannelAndRoute(user)
    await user.click(screen.getByTestId('sms-routing-save-button'))

    expect(await screen.findByTestId('sms-routing-save-error')).toHaveTextContent(
      /unknown region code/i
    )
    expect(screen.getByTestId('sms-routing-channel-0-id-input')).toHaveValue('aliyun-main')
    expect(screen.getByTestId('sms-routing-route-0-regions-input')).toHaveValue('CN')
  })

  it('clears routing through the confirm dialog and surfaces the delete guard 400', async () => {
    mockRoutingData = {
      mode: 'routed',
      channels: [existingChannel],
      routes: [{ id: 'r-1', name: 'CN route', channelId: 'aliyun-main', regions: ['CN'] }],
    }
    const { onMutated } = renderPanel({
      smsStatus: { mode: 'routed', channelCount: 1, routeCount: 1, allowedRegions: ['CN'] },
      phoneLoginEnabled: true,
    })
    await screen.findByTestId('sms-routing-clear-button')

    await user.click(screen.getByTestId('sms-routing-clear-button'))
    expect(screen.getByTestId('sms-routing-clear-dialog')).toBeInTheDocument()
    await user.click(screen.getByTestId('sms-routing-clear-confirm-button'))

    await waitFor(() => {
      expect(mockDelete).toHaveBeenCalledTimes(1)
      expect(queryFnCalls).toBeGreaterThanOrEqual(2)
      expect(screen.queryByTestId('sms-routing-clear-dialog')).not.toBeInTheDocument()
    })

    // Backend guard: phone login on without a complete single-channel config.
    mockDelete.mockResolvedValue({
      data: undefined,
      error: { status: 400, message: 'single channel incomplete' },
    })
    await user.click(screen.getByTestId('sms-routing-clear-button'))
    await user.click(screen.getByTestId('sms-routing-clear-confirm-button'))
    expect(await screen.findByTestId('sms-routing-save-error')).toHaveTextContent(
      /single channel incomplete/i
    )
  })

  it('disables removing a channel that a route still references', async () => {
    mockRoutingData = {
      mode: 'routed',
      channels: [existingChannel],
      routes: [{ id: 'r-1', name: 'CN route', channelId: 'aliyun-main', regions: ['CN'] }],
    }
    renderPanel({
      smsStatus: { mode: 'routed', channelCount: 1, routeCount: 1, allowedRegions: ['CN'] },
    })
    await screen.findByTestId('sms-routing-channel-0-in-use-hint')

    expect(screen.getByTestId('sms-routing-channel-0-in-use-hint')).toBeInTheDocument()
    expect(screen.getByTestId('sms-routing-channel-0-remove-button')).toBeDisabled()
  })

  it('view-only admins see disabled controls and no save/clear write path', async () => {
    renderPanel({ canManage: false })
    await screen.findByTestId('sms-routing-readonly-note')

    expect(screen.getByTestId('sms-routing-readonly-note')).toBeInTheDocument()
    expect(screen.getByTestId('sms-routing-add-channel-button')).toBeDisabled()
    expect(screen.getByTestId('sms-routing-add-route-button')).toBeDisabled()
    expect(screen.getByTestId('sms-routing-save-button')).toBeDisabled()
    expect(screen.queryByTestId('sms-routing-clear-button')).not.toBeInTheDocument()
  })

  it('legacy mode hides the clear affordance; routed mode shows it', async () => {
    const { unmount } = renderPanel({
      smsStatus: { mode: 'legacy', channelCount: 0, routeCount: 0, allowedRegions: [] },
    })
    await screen.findByTestId('sms-routing-save-button')
    expect(screen.queryByTestId('sms-routing-clear-button')).not.toBeInTheDocument()
    unmount()

    renderPanel({
      smsStatus: { mode: 'routed', channelCount: 1, routeCount: 1, allowedRegions: ['CN'] },
    })
    await screen.findByTestId('sms-routing-clear-button')
    expect(screen.getByTestId('sms-routing-clear-button')).toBeInTheDocument()
  })

  it('offers quick region chips that append to the route whitelist input', async () => {
    renderPanel()
    await screen.findByTestId('sms-routing-add-channel-button')
    await addFilledChannelAndRoute(user)

    await user.click(screen.getByTestId('sms-routing-route-0-region-chip-US'))

    expect(screen.getByTestId('sms-routing-route-0-regions-input')).toHaveValue('CN, US')
    await user.click(screen.getByTestId('sms-routing-route-0-region-chip-CN'))
    expect(screen.getByTestId('sms-routing-route-0-regions-input')).toHaveValue('CN, US')
  })
})
