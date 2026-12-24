import { describe, it, expect, vi, beforeEach } from 'vitest'
import { screen, waitFor } from '@testing-library/react'
import { userEvent } from '@testing-library/user-event'
import React from 'react'
import { EmailConfigForm } from '../email-config-form'
import { renderWithProviders } from '@/test/utils/render'
import type { EmailConfigForm as EmailConfigFormValues } from '@/lib/schemas/realm-config'

vi.mock('@/lib/api-generated/sdk.gen', () => ({
  emailTest: vi.fn(),
}))

vi.mock('@/lib/api-utils', () => ({
  handleApiResponse: vi.fn((response) => response.data),
}))

import { emailTest } from '@/lib/api-generated/sdk.gen'
import { handleApiResponse } from '@/lib/api-utils'

describe('EmailConfigForm', () => {
  const mockOnSave = vi.fn()
  const defaultProps = {
    onSave: mockOnSave,
    isLoading: false,
  }

  beforeEach(() => {
    mockOnSave.mockClear()
    vi.mocked(emailTest).mockReset()
    vi.mocked(handleApiResponse).mockReset()
  })

  it('GIVEN initial resend config WHEN rendering THEN should display resend fields', () => {
    const initialConfig: EmailConfigFormValues = {
      provider: 'resend',
      fromAddress: 'noreply@example.com',
      resendApiKey: 're_test_key',
      smtpPort: '587',
      smtpEncryption: 'starttls',
    }

    renderWithProviders(<EmailConfigForm {...defaultProps} initialConfig={initialConfig} />)

    const resendRadio = screen.getByTestId('email-provider-resend')
    expect(resendRadio).toBeChecked()

    const fromInput = screen.getByTestId('email-from-address-input') as HTMLInputElement
    expect(fromInput.value).toBe('noreply@example.com')

    expect(screen.getByTestId('email-resend-api-key-input')).toBeInTheDocument()
    expect(screen.queryByTestId('email-smtp-host-input')).not.toBeInTheDocument()
  })

  it('GIVEN initial smtp config WHEN rendering THEN should display smtp fields', () => {
    const initialConfig: EmailConfigFormValues = {
      provider: 'smtp',
      fromAddress: 'noreply@example.com',
      smtpHost: 'smtp.example.com',
      smtpPort: '465',
      smtpUsername: 'user@example.com',
      smtpPassword: 'password123',
      smtpEncryption: 'ssl',
    }

    renderWithProviders(<EmailConfigForm {...defaultProps} initialConfig={initialConfig} />)

    const smtpRadio = screen.getByTestId('email-provider-smtp')
    expect(smtpRadio).toBeChecked()

    expect(screen.getByTestId('email-smtp-host-input')).toBeInTheDocument()
    expect(screen.getByTestId('email-smtp-port-input')).toBeInTheDocument()
    expect(screen.getByTestId('email-smtp-encryption-select')).toBeInTheDocument()
    expect(screen.getByTestId('email-smtp-username-input')).toBeInTheDocument()
    expect(screen.getByTestId('email-smtp-password-input')).toBeInTheDocument()
    expect(screen.queryByTestId('email-resend-api-key-input')).not.toBeInTheDocument()
  })

  // Hint must carry Resend's real free-tier numbers; the external link opens with
  // noopener so the admin console tab is never navigated away.
  it('GIVEN provider is resend WHEN rendering THEN should show the free-quota hint with a safe official-site link', () => {
    renderWithProviders(<EmailConfigForm {...defaultProps} />)

    const hint = screen.getByTestId('email-resend-quota-hint')
    expect(hint).toHaveTextContent('100 emails/day')
    expect(hint).toHaveTextContent('3,000 emails/month')

    const link = screen.getByTestId('email-resend-official-link')
    expect(link).toHaveAttribute('href', 'https://resend.com')
    expect(link).toHaveAttribute('target', '_blank')
    expect(link).toHaveAttribute('rel', 'noopener noreferrer')
  })

  it('GIVEN provider is smtp WHEN rendering THEN should hide the resend free-quota hint', () => {
    const initialConfig: EmailConfigFormValues = {
      provider: 'smtp',
      fromAddress: 'noreply@example.com',
      smtpHost: 'smtp.example.com',
      smtpPort: '465',
      smtpUsername: 'user@example.com',
      smtpPassword: 'password123',
      smtpEncryption: 'ssl',
    }

    renderWithProviders(<EmailConfigForm {...defaultProps} initialConfig={initialConfig} />)

    expect(screen.queryByTestId('email-resend-quota-hint')).not.toBeInTheDocument()
    expect(screen.queryByTestId('email-resend-official-link')).not.toBeInTheDocument()
  })

  it('GIVEN provider is resend WHEN switching to smtp THEN should show smtp fields and hide resend fields', async () => {
    renderWithProviders(<EmailConfigForm {...defaultProps} />)

    expect(screen.getByTestId('email-resend-api-key-input')).toBeInTheDocument()
    expect(screen.queryByTestId('email-smtp-host-input')).not.toBeInTheDocument()

    await userEvent.click(screen.getByTestId('email-provider-smtp'))

    await waitFor(() => {
      expect(screen.getByTestId('email-smtp-host-input')).toBeInTheDocument()
      expect(screen.getByTestId('email-smtp-port-input')).toBeInTheDocument()
      expect(screen.getByTestId('email-smtp-encryption-select')).toBeInTheDocument()
      expect(screen.getByTestId('email-smtp-username-input')).toBeInTheDocument()
      expect(screen.getByTestId('email-smtp-password-input')).toBeInTheDocument()
    })

    expect(screen.queryByTestId('email-resend-api-key-input')).not.toBeInTheDocument()
  })

  it('GIVEN provider is smtp WHEN switching to resend THEN should show resend fields and hide smtp fields', async () => {
    const initialConfig: EmailConfigFormValues = {
      provider: 'smtp',
      fromAddress: 'test@example.com',
      smtpHost: 'smtp.example.com',
      smtpPort: '587',
      smtpEncryption: 'starttls',
    }

    renderWithProviders(<EmailConfigForm {...defaultProps} initialConfig={initialConfig} />)

    expect(screen.getByTestId('email-smtp-host-input')).toBeInTheDocument()
    expect(screen.queryByTestId('email-resend-api-key-input')).not.toBeInTheDocument()

    await userEvent.click(screen.getByTestId('email-provider-resend'))

    await waitFor(() => {
      expect(screen.getByTestId('email-resend-api-key-input')).toBeInTheDocument()
    })

    expect(screen.queryByTestId('email-smtp-host-input')).not.toBeInTheDocument()
  })

  it('GIVEN valid form WHEN clicking save THEN should call onSave with form values', async () => {
    mockOnSave.mockResolvedValue(undefined)
    renderWithProviders(<EmailConfigForm {...defaultProps} />)

    await userEvent.type(screen.getByTestId('email-from-address-input'), 'noreply@example.com')
    await userEvent.click(screen.getByTestId('email-save-button'))

    await waitFor(() => {
      expect(mockOnSave).toHaveBeenCalledWith(
        expect.objectContaining({
          provider: 'resend',
          fromAddress: 'noreply@example.com',
        })
      )
    })
  })

  it('GIVEN emailStatus is configured WHEN rendering THEN should show green badge', () => {
    renderWithProviders(
      <EmailConfigForm {...defaultProps} emailStatus={{ configured: true, missingFields: [] }} />
    )

    const badge = screen.getByTestId('email-config-status-badge')
    expect(badge).toBeInTheDocument()
    expect(badge.textContent).toBe('Email is configured')
  })

  it('GIVEN emailStatus is not configured WHEN rendering THEN should show amber badge', () => {
    renderWithProviders(
      <EmailConfigForm
        {...defaultProps}
        emailStatus={{ configured: false, missingFields: ['provider', 'from_address'] }}
      />
    )

    const badge = screen.getByTestId('email-config-status-badge')
    expect(badge).toBeInTheDocument()
    expect(badge.textContent).toBe('Email is not configured')
  })

  it('GIVEN no emailStatus WHEN rendering THEN should not show badge', () => {
    renderWithProviders(<EmailConfigForm {...defaultProps} />)

    expect(screen.queryByTestId('email-config-status-badge')).not.toBeInTheDocument()
  })

  it('GIVEN test email succeeds WHEN clicking test button THEN should show success message', async () => {
    vi.mocked(emailTest).mockResolvedValue({
      data: { success: true, message: 'Test email sent' },
      error: undefined,
    } as never)
    vi.mocked(handleApiResponse).mockReturnValue({ success: true, message: 'Test email sent' })

    renderWithProviders(<EmailConfigForm {...defaultProps} />)

    await userEvent.type(screen.getByTestId('email-test-recipient-input'), 'test@example.com')
    await userEvent.click(screen.getByTestId('email-test-button'))

    await waitFor(() => {
      expect(screen.getByTestId('email-test-success')).toBeInTheDocument()
    })
  })

  it('GIVEN test email fails WHEN clicking test button THEN should show error message', async () => {
    vi.mocked(handleApiResponse).mockImplementation(() => {
      throw new Error('Failed to send test email')
    })

    renderWithProviders(<EmailConfigForm {...defaultProps} />)

    await userEvent.type(screen.getByTestId('email-test-recipient-input'), 'test@example.com')
    await userEvent.click(screen.getByTestId('email-test-button'))

    await waitFor(() => {
      expect(screen.getByTestId('email-test-error')).toBeInTheDocument()
    })
  })

  // OTP switches gated on emailStatus.configured: enabling OTP without email would silently break login.
  describe('Email-OTP integration', () => {
    const mockOnSaveOtp = vi.fn()
    const propsWithOtp = {
      ...defaultProps,
      onSaveEmailOtp: mockOnSaveOtp,
    }

    beforeEach(() => {
      mockOnSaveOtp.mockClear()
    })

    it('GIVEN email not configured WHEN hovering the disabled OTP switches THEN should explain the reason in a tooltip', async () => {
      renderWithProviders(
        <EmailConfigForm
          {...propsWithOtp}
          emailStatus={{ configured: false, missingFields: ['provider'] }}
        />
      )

      expect(screen.getByTestId('email-otp-section')).toBeInTheDocument()
      expect(screen.getByTestId('email-otp-enabled-switch')).toBeDisabled()
      expect(screen.getByTestId('email-otp-auto-register-switch')).toBeDisabled()
      expect(screen.getByTestId('email-otp-save-button')).toBeDisabled()

      await userEvent.hover(screen.getByTestId('email-otp-enabled-switch-tooltip-trigger'))
      expect(await screen.findByTestId('email-otp-enabled-switch-tooltip')).toHaveTextContent(
        'Email configuration is required before enabling Email Code login'
      )
      expect(
        screen.getByTestId('email-otp-auto-register-switch-tooltip-trigger')
      ).toBeInTheDocument()
    })

    it('GIVEN email configured WHEN rendering THEN should enable OTP switches and show no tooltip', () => {
      renderWithProviders(
        <EmailConfigForm {...propsWithOtp} emailStatus={{ configured: true, missingFields: [] }} />
      )

      expect(screen.getByTestId('email-otp-enabled-switch')).not.toBeDisabled()
      expect(screen.getByTestId('email-otp-auto-register-switch')).not.toBeDisabled()
      expect(screen.getByTestId('email-otp-save-button')).not.toBeDisabled()
      expect(
        screen.queryByTestId('email-otp-enabled-switch-tooltip-trigger')
      ).not.toBeInTheDocument()
    })

    it('GIVEN no onSaveEmailOtp provided WHEN rendering THEN should not render the OTP section', () => {
      // Without the OTP save handler the merged OTP block stays hidden (email-only usage intact).
      renderWithProviders(<EmailConfigForm {...defaultProps} />)

      expect(screen.queryByTestId('email-otp-section')).not.toBeInTheDocument()
    })

    it('GIVEN email configured WHEN toggling enabled and saving THEN should call onSaveEmailOtp with the OTP values', async () => {
      mockOnSaveOtp.mockResolvedValue(undefined)
      renderWithProviders(
        <EmailConfigForm {...propsWithOtp} emailStatus={{ configured: true, missingFields: [] }} />
      )

      await userEvent.click(screen.getByTestId('email-otp-enabled-switch'))
      await userEvent.click(screen.getByTestId('email-otp-save-button'))

      await waitFor(() => {
        expect(mockOnSaveOtp).toHaveBeenCalledWith({
          enabled: true,
          autoRegister: false,
        })
      })
    })
  })
})
