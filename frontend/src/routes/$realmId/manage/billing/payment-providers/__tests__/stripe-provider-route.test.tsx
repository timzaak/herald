/**
 * Stripe provider route — 失败不得渲染成“未配置”（UX-02）。
 *
 * SDK 失败被折成空列表会让页面判定“未配置支付服务商”并渲染创建表单，
 * 管理员重新填写配置会掩盖真实故障。失败必须显示错误与重试。
 */
import { describe, it, expect, afterEach, vi } from 'vitest'
import { render, screen, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { Suspense } from 'react'

const mockListPaymentProviders = vi.fn()
const mockListRealmConfigs = vi.fn()

vi.mock('@/lib/api-generated', () => ({
  listPaymentProviders: (...args: unknown[]) => mockListPaymentProviders(...args),
}))

vi.mock('@/lib/api-generated/sdk.gen', () => ({
  listRealmConfigs: (...args: unknown[]) => mockListRealmConfigs(...args),
}))

vi.mock('@/lib/realm-routing', () => ({
  useResolvedRealmId: () => 'realm-1',
}))

vi.mock('@/components/billing/StripeConfigForm', () => ({
  StripeConfigFormPage: () => <div data-testid="stripe-form-page" />,
}))

vi.mock('@tanstack/react-router', () => ({
  createFileRoute: () => {
    const routeObj = { useParams: () => ({ realmId: 'realm-1' }) }
    return (config: Record<string, unknown>) => ({ ...routeObj, ...config })
  },
}))

import { StripeConfigRoute } from '../stripe'

function renderRoute() {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  })
  return render(
    <QueryClientProvider client={queryClient}>
      <Suspense fallback={<div data-testid="suspense-loading">Loading</div>}>
        <StripeConfigRoute />
      </Suspense>
    </QueryClientProvider>
  )
}

describe('StripeConfigRoute — 加载失败显示错误与重试（UX-02）', () => {
  afterEach(() => {
    vi.clearAllMocks()
  })

  it('GIVEN 服务商列表接口返回 500 WHEN 页面加载 THEN 显示错误与重试，不渲染创建表单', async () => {
    mockListPaymentProviders.mockResolvedValue({
      data: undefined,
      error: { status: 500, code: 'internal', message: 'Database unavailable' },
    })
    renderRoute()

    expect(await screen.findByRole('alert')).toBeInTheDocument()
    expect(screen.getByRole('button', { name: /retry|重试/i })).toBeInTheDocument()
    expect(screen.queryByTestId('stripe-form-page')).not.toBeInTheDocument()
  })

  it('GIVEN 点击重试后接口恢复 WHEN 重试成功 THEN 渲染配置表单', async () => {
    const user = (await import('@testing-library/user-event')).default.setup({ delay: null })
    mockListPaymentProviders.mockResolvedValueOnce({
      data: undefined,
      error: { status: 500, code: 'internal', message: 'Database unavailable' },
    })
    renderRoute()

    await screen.findByRole('alert')
    mockListPaymentProviders.mockResolvedValue({
      data: { providers: [{ platform: 'stripe' }] },
      error: undefined,
    })
    // 编辑模式下第二个查询（realm 配置）也要成功，否则页面仍处于错误态。
    mockListRealmConfigs.mockResolvedValue({ data: [], error: undefined })

    await user.click(screen.getByRole('button', { name: /retry|重试/i }))

    await waitFor(() => expect(screen.getByTestId('stripe-form-page')).toBeInTheDocument())
    expect(screen.queryByRole('alert')).not.toBeInTheDocument()
  })
})
