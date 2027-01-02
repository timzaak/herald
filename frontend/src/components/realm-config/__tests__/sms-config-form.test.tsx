import { describe, it, expect, vi, beforeEach } from 'vitest'
import { screen, waitFor } from '@testing-library/react'
import { userEvent } from '@testing-library/user-event'
import React from 'react'
import { SmsConfigForm } from '../sms-config-form'
import { buildSmsConfigRequest } from '@/lib/realm-config-utils'
import { renderWithProviders } from '@/test/utils/render'
import type { SmsConfigForm as SmsConfigFormValues } from '@/lib/schemas/realm-config'

vi.mock('@/lib/api-generated/sdk.gen', () => ({
  smsTest: vi.fn(),
}))

vi.mock('@/lib/api-utils', () => ({
  handleApiResponse: vi.fn((response) => response.data),
}))

describe('SmsConfigForm', () => {
  const mockOnSave = vi.fn()
  const mockOnSavePhoneLogin = vi.fn()
  const defaultProps = {
    onSave: mockOnSave,
    onSavePhoneLogin: mockOnSavePhoneLogin,
    isLoading: false,
  }

  beforeEach(() => {
    mockOnSave.mockClear()
    mockOnSavePhoneLogin.mockClear()
  })

  const aliyunConfig: SmsConfigFormValues = {
    provider: 'aliyun',
    aliyunAccessKeyId: 'LTAI-test',
    aliyunAccessKeySecret: '••••••••',
    aliyunSignName: 'Herald',
    aliyunTemplateCode: 'SMS_123',
  }

  it('GIVEN the channel is configured WHEN rendering THEN the phone-login switch is enabled with no tooltip', () => {
    renderWithProviders(
      <SmsConfigForm
        {...defaultProps}
        initialConfig={aliyunConfig}
        smsStatus={{ configured: true, provider: 'aliyun', missingFields: [] }}
        phoneLoginInitialConfig={{ enabled: false, defaultCountryCode: 'CN' }}
      />
    )

    const switchEl = screen.getByTestId('phone-login-enabled-switch')
    expect(switchEl).not.toBeDisabled()
    expect(screen.queryByTestId('phone-login-enabled-switch-tooltip')).not.toBeInTheDocument()
  })

  it('GIVEN the channel is not configured WHEN rendering THEN the switch is disabled and the reason is attached', () => {
    renderWithProviders(
      <SmsConfigForm
        {...defaultProps}
        initialConfig={aliyunConfig}
        smsStatus={{ configured: false, provider: null, missingFields: ['access_key_id'] }}
        phoneLoginInitialConfig={{ enabled: false, defaultCountryCode: 'CN' }}
      />
    )

    const switchEl = screen.getByTestId('phone-login-enabled-switch')
    expect(switchEl).toBeDisabled()
    expect(screen.getByTestId('phone-login-enabled-switch-tooltip-trigger')).toBeInTheDocument()
    expect(screen.getByTestId('sms-missing-fields')).toHaveTextContent('access_key_id')
  })

  it('GIVEN no status yet WHEN rendering THEN the switch defaults to disabled (fail-closed on loading)', () => {
    renderWithProviders(
      <SmsConfigForm
        {...defaultProps}
        initialConfig={aliyunConfig}
        smsStatus={null}
        phoneLoginInitialConfig={{ enabled: false, defaultCountryCode: 'CN' }}
      />
    )

    expect(screen.getByTestId('phone-login-enabled-switch')).toBeDisabled()
  })

  it('GIVEN an unmasked secret edit WHEN saving THEN the new secret is submitted as a secret row', async () => {
    const user = userEvent.setup()
    mockOnSave.mockResolvedValue(undefined)
    renderWithProviders(
      <SmsConfigForm
        {...defaultProps}
        initialConfig={{ ...aliyunConfig, aliyunAccessKeySecret: 'brand-new-secret' }}
        smsStatus={{ configured: true, provider: 'aliyun', missingFields: [] }}
      />
    )

    await user.click(screen.getByTestId('sms-save-button'))

    await waitFor(() => {
      expect(mockOnSave).toHaveBeenCalledTimes(1)
    })
    const saved = mockOnSave.mock.calls[0][0] as SmsConfigFormValues
    expect(saved.aliyunAccessKeySecret).toBe('brand-new-secret')
  })

  it('GIVEN the masked placeholder WHEN building the request THEN unchanged secrets are omitted', () => {
    const rows = buildSmsConfigRequest(aliyunConfig)

    const keys = rows.map((row) => row.configKey)
    // The masked value never round-trips (server-side masking means "unchanged");
    // empty rows are omitted — a cleared saved row is deleted instead, via
    // clearedSmsConfigKeys in the settings save flow.
    expect(keys).not.toContain('aliyun_access_key_secret')
    expect(keys).toEqual(
      expect.arrayContaining([
        'provider',
        'aliyun_access_key_id',
        'aliyun_sign_name',
        'aliyun_template_code',
      ])
    )
    expect(rows.every((row) => row.configType === 'sms')).toBe(true)
  })

  it('GIVEN a fresh twilio secret WHEN building the request THEN the twilio secret row is included', () => {
    const rows = buildSmsConfigRequest({
      provider: 'twilio',
      twilioAccountSid: 'AC123',
      twilioAuthToken: 'fresh-token',
      twilioFrom: '+15017122661',
      twilioContentSid: 'HX123',
    })

    const secretRow = rows.find((row) => row.configKey === 'twilio_auth_token')
    expect(secretRow).toMatchObject({ configValue: 'fresh-token', isSecret: true })
  })

  it('GIVEN the provider radio WHEN switching providers THEN the visible field set follows', async () => {
    const user = userEvent.setup()
    renderWithProviders(
      <SmsConfigForm
        {...defaultProps}
        initialConfig={aliyunConfig}
        smsStatus={{ configured: true, provider: 'aliyun', missingFields: [] }}
      />
    )

    expect(screen.getByTestId('sms-aliyun-access-key-id-input')).toBeInTheDocument()
    expect(screen.queryByTestId('sms-twilio-account-sid-input')).not.toBeInTheDocument()

    await user.click(screen.getByRole('radio', { name: /twilio/i }))

    expect(screen.getByTestId('sms-twilio-account-sid-input')).toBeInTheDocument()
    expect(screen.queryByTestId('sms-aliyun-access-key-id-input')).not.toBeInTheDocument()
  })

  it('GIVEN routed mode WHEN rendering THEN the mode badge and allowed-regions summary show', () => {
    // US-SP-005: the admin must see at a glance that multi-channel routing is
    // active and which regions the whitelist currently admits.
    renderWithProviders(
      <SmsConfigForm
        {...defaultProps}
        initialConfig={aliyunConfig}
        smsStatus={{
          configured: true,
          provider: null,
          missingFields: [],
          mode: 'routed',
          channelCount: 2,
          routeCount: 3,
          allowedRegions: ['CN', 'US', 'CA'],
        }}
      />
    )

    expect(screen.getByTestId('sms-config-mode-badge')).toHaveTextContent(/2/)
    expect(screen.getByTestId('sms-config-mode-badge')).toHaveTextContent(/3/)
    expect(screen.getByTestId('sms-config-allowed-regions')).toHaveTextContent('CN, US, CA')
  })

  it('GIVEN legacy mode WHEN rendering THEN no routed badge or region summary appears', () => {
    renderWithProviders(
      <SmsConfigForm
        {...defaultProps}
        initialConfig={aliyunConfig}
        smsStatus={{
          configured: true,
          provider: 'aliyun',
          missingFields: [],
          mode: 'legacy',
          channelCount: 0,
          routeCount: 0,
          allowedRegions: [],
        }}
      />
    )

    expect(screen.queryByTestId('sms-config-mode-badge')).not.toBeInTheDocument()
    expect(screen.queryByTestId('sms-config-allowed-regions')).not.toBeInTheDocument()
  })

  it('GIVEN an optional test language WHEN sending the test SMS THEN locale rides the request and dispatch metadata renders', async () => {
    const user = userEvent.setup()
    const { smsTest } = await import('@/lib/api-generated/sdk.gen')
    vi.mocked(smsTest).mockResolvedValue({
      data: {
        message: 'sent',
        maskedPhone: '138****8000',
        channelId: 'twilio-intl',
        provider: 'twilio',
        resolvedLocale: 'zh-CN',
        templateId: 'HX999',
      },
    } as never)

    renderWithProviders(
      <SmsConfigForm
        {...defaultProps}
        initialConfig={aliyunConfig}
        smsStatus={{ configured: true, provider: 'aliyun', missingFields: [] }}
      />
    )

    await user.type(screen.getByTestId('sms-test-phone-input'), '+8613800138000')
    await user.type(screen.getByTestId('sms-test-locale-input'), 'zh-CN')
    await user.click(screen.getByTestId('sms-test-send-button'))

    await waitFor(() => {
      expect(smsTest).toHaveBeenCalledWith({
        body: { phone: '+8613800138000', locale: 'zh-CN' },
      })
    })
    const meta = await screen.findByTestId('sms-test-dispatch-meta')
    expect(meta).toHaveTextContent('twilio-intl')
    expect(meta).toHaveTextContent('zh-CN')
    expect(meta).toHaveTextContent('HX999')
  })

  it('GIVEN a legacy single-channel dispatch WHEN the test SMS hits no route THEN the meta names the single channel', async () => {
    const user = userEvent.setup()
    const { smsTest } = await import('@/lib/api-generated/sdk.gen')
    vi.mocked(smsTest).mockResolvedValue({
      data: {
        message: 'sent',
        maskedPhone: '138****8000',
        channelId: null,
        provider: 'aliyun',
        resolvedLocale: 'en',
        templateId: 'SMS_123',
      },
    } as never)

    renderWithProviders(
      <SmsConfigForm
        {...defaultProps}
        initialConfig={aliyunConfig}
        smsStatus={{ configured: true, provider: 'aliyun', missingFields: [] }}
      />
    )

    await user.type(screen.getByTestId('sms-test-phone-input'), '+8613800138000')
    await user.click(screen.getByTestId('sms-test-send-button'))

    const meta = await screen.findByTestId('sms-test-dispatch-meta')
    expect(meta).toHaveTextContent(/single channel|单通道/i)
  })

  it('renders no per-region or per-tenant cost/quota inputs anywhere (DEC-support-phone-007)', () => {
    // WHY: quota management was explicitly deferred; its UI must not leak in.
    renderWithProviders(
      <SmsConfigForm
        {...defaultProps}
        initialConfig={aliyunConfig}
        smsStatus={{
          configured: true,
          provider: null,
          missingFields: [],
          mode: 'routed',
          channelCount: 1,
          routeCount: 1,
          allowedRegions: ['CN'],
        }}
      />
    )

    expect(screen.queryByTestId(/quota/i)).not.toBeInTheDocument()
    expect(screen.queryByTestId(/cost/i)).not.toBeInTheDocument()
    expect(screen.queryByText(/quota/i)).not.toBeInTheDocument()
  })
})
