import { describe, it, expect, vi, beforeEach } from 'vitest'
import { render, screen, waitFor } from '@testing-library/react'
import { userEvent } from '@testing-library/user-event'
import { RegistrationConfigForm } from '../registration-config-form'
import type { RegistrationConfigForm as RegistrationConfigFormData } from '@/lib/schemas/realm-config'

describe('RegistrationConfigForm', () => {
  const mockOnSave = vi.fn()
  const defaultProps = {
    realmId: 'admin',
    onSave: mockOnSave,
    isLoading: false,
  }

  beforeEach(() => {
    mockOnSave.mockClear()
  })

  it('GIVEN initial config provided WHEN rendering THEN should display configuration values', async () => {
    const initialConfig: RegistrationConfigFormData = {
      enabled: false,
      requireEmailVerification: true,
    }

    const screen = render(
      <RegistrationConfigForm {...defaultProps} initialConfig={initialConfig} />
    )

    const enabledSwitch = screen.getByTestId('reg-enabled-switch')
    expect(enabledSwitch).not.toBeChecked()

    const requireEmailSwitch = screen.getByTestId('reg-require-email-switch')
    expect(requireEmailSwitch).toBeChecked()
  })

  it('GIVEN user toggles switches WHEN submitting form THEN should call onSave with config', async () => {
    mockOnSave.mockResolvedValue(undefined)
    const screen = render(<RegistrationConfigForm {...defaultProps} />)

    const enabledSwitch = screen.getByTestId('reg-enabled-switch')
    await userEvent.click(enabledSwitch)

    const saveButton = screen.getByTestId('reg-save-button')
    await userEvent.click(saveButton)

    await waitFor(() => {
      expect(mockOnSave).toHaveBeenCalledWith({
        enabled: false,
        requireEmailVerification: true,
      })
    })
  })

  it('GIVEN initial config allows registration without email verification WHEN rendering THEN should display switches correctly', async () => {
    const initialConfig: RegistrationConfigFormData = {
      enabled: true,
      requireEmailVerification: false,
    }

    const screen = render(
      <RegistrationConfigForm {...defaultProps} initialConfig={initialConfig} />
    )

    const enabledSwitch = screen.getByTestId('reg-enabled-switch')
    expect(enabledSwitch).toBeChecked()

    const requireEmailSwitch = screen.getByTestId('reg-require-email-switch')
    expect(requireEmailSwitch).not.toBeChecked()
  })

  it('GIVEN email not configured WHEN rendering THEN should disable requireEmailVerification switch', async () => {
    const screen = render(<RegistrationConfigForm {...defaultProps} emailConfigured={false} />)

    const requireEmailSwitch = screen.getByTestId('reg-require-email-switch')
    expect(requireEmailSwitch).toBeDisabled()
  })

  it('GIVEN email not configured WHEN hovering the disabled switch THEN should explain the reason in a tooltip', async () => {
    const user = userEvent.setup()
    const screen = render(<RegistrationConfigForm {...defaultProps} emailConfigured={false} />)

    expect(screen.queryByTestId('email-config-required-hint')).not.toBeInTheDocument()

    await user.hover(screen.getByTestId('reg-require-email-switch-tooltip-trigger'))
    expect(await screen.findByTestId('reg-require-email-switch-tooltip')).toHaveTextContent(
      'Email verification requires email configuration'
    )
  })

  it('GIVEN email configured WHEN rendering THEN should enable requireEmailVerification switch', async () => {
    const screen = render(<RegistrationConfigForm {...defaultProps} emailConfigured={true} />)

    const requireEmailSwitch = screen.getByTestId('reg-require-email-switch')
    expect(requireEmailSwitch).not.toBeDisabled()
    expect(screen.queryByTestId('reg-require-email-switch-tooltip-trigger')).not.toBeInTheDocument()
  })

  // With email unconfigured the switch reflects the effective state (OFF), not the DB
  // value (ON): avoids the ambiguous "ON + disabled" visual.
  it('GIVEN email not configured and DB requireEmailVerification=true WHEN rendering THEN should show switch OFF (not ON+disabled)', async () => {
    const initialConfig: RegistrationConfigFormData = {
      enabled: true,
      requireEmailVerification: true,
    }

    const screen = render(
      <RegistrationConfigForm
        {...defaultProps}
        initialConfig={initialConfig}
        emailConfigured={false}
      />
    )

    const requireEmailSwitch = screen.getByTestId('reg-require-email-switch')
    expect(requireEmailSwitch).toBeDisabled()
    expect(requireEmailSwitch).not.toBeChecked()
  })

  // Opening registration is the consent moment; default-template agreements must
  // route the save through the reminder first.
  describe('agreements reminder dialog', () => {
    it('GIVEN enabling registration while agreements still use platform defaults WHEN saving THEN intercepts with the reminder and saves only after confirmation', async () => {
      mockOnSave.mockResolvedValue(undefined)
      const screen = render(
        <RegistrationConfigForm
          {...defaultProps}
          initialConfig={{ enabled: false, requireEmailVerification: true }}
          agreementsUsingDefault
          onGoToLegal={() => {}}
        />
      )
      const user = userEvent.setup()

      await user.click(screen.getByTestId('reg-enabled-switch'))
      await user.click(screen.getByTestId('reg-save-button'))

      expect(mockOnSave).not.toHaveBeenCalled()
      expect(await screen.findByTestId('reg-agreement-dialog-title')).toBeInTheDocument()

      await user.click(screen.getByTestId('reg-agreement-dialog-confirm'))
      await waitFor(() => {
        expect(mockOnSave).toHaveBeenCalledWith({
          enabled: true,
          requireEmailVerification: true,
        })
      })
    })

    it('GIVEN the reminder dialog WHEN choosing go-to-agreements THEN navigates without saving', async () => {
      const onGoToLegal = vi.fn()
      const screen = render(
        <RegistrationConfigForm
          {...defaultProps}
          initialConfig={{ enabled: false, requireEmailVerification: true }}
          agreementsUsingDefault
          onGoToLegal={onGoToLegal}
        />
      )
      const user = userEvent.setup()

      await user.click(screen.getByTestId('reg-enabled-switch'))
      await user.click(screen.getByTestId('reg-save-button'))
      await user.click(await screen.findByTestId('reg-agreement-dialog-go-legal'))

      expect(onGoToLegal).toHaveBeenCalledTimes(1)
      expect(mockOnSave).not.toHaveBeenCalled()
    })

    it('GIVEN agreements already customized WHEN enabling registration THEN saves without the reminder', async () => {
      mockOnSave.mockResolvedValue(undefined)
      const screen = render(
        <RegistrationConfigForm
          {...defaultProps}
          initialConfig={{ enabled: false, requireEmailVerification: true }}
          agreementsUsingDefault={false}
          onGoToLegal={() => {}}
        />
      )
      const user = userEvent.setup()

      await user.click(screen.getByTestId('reg-enabled-switch'))
      await user.click(screen.getByTestId('reg-save-button'))

      await waitFor(() => {
        expect(mockOnSave).toHaveBeenCalledWith({
          enabled: true,
          requireEmailVerification: true,
        })
      })
      expect(screen.queryByTestId('reg-agreement-dialog-title')).not.toBeInTheDocument()
    })

    it('GIVEN registration already enabled WHEN saving other changes THEN does not nag with the reminder', async () => {
      mockOnSave.mockResolvedValue(undefined)
      const screen = render(
        <RegistrationConfigForm
          {...defaultProps}
          initialConfig={{ enabled: true, requireEmailVerification: true }}
          agreementsUsingDefault
          onGoToLegal={() => {}}
        />
      )
      const user = userEvent.setup()

      await user.click(screen.getByTestId('reg-require-email-switch'))
      await user.click(screen.getByTestId('reg-save-button'))

      await waitFor(() => {
        expect(mockOnSave).toHaveBeenCalledWith({
          enabled: true,
          requireEmailVerification: false,
        })
      })
      expect(screen.queryByTestId('reg-agreement-dialog-title')).not.toBeInTheDocument()
    })
  })
})
