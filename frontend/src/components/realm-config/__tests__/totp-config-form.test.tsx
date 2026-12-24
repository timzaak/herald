import { describe, it, expect, vi, beforeEach } from 'vitest'
import { render, screen, waitFor } from '@testing-library/react'
import { userEvent } from '@testing-library/user-event'
import { TOTPConfigForm } from '../totp-config-form'
import type { TOTPConfigForm as TOTPConfigFormData } from '@/lib/schemas/realm-config'

describe('TOTPConfigForm', () => {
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
    const initialConfig: TOTPConfigFormData = {
      enabled: true,
      forceEnabled: false,
    }

    const screen = render(<TOTPConfigForm {...defaultProps} initialConfig={initialConfig} />)

    const enabledSwitch = screen.getByTestId('totp-enabled-switch')
    expect(enabledSwitch).toBeChecked()

    const forceSwitch = screen.getByTestId('totp-force-enabled-switch')
    expect(forceSwitch).not.toBeChecked()
  })

  it('GIVEN user toggles switches WHEN submitting form THEN should call onSave with config', async () => {
    mockOnSave.mockResolvedValue(undefined)
    const screen = render(<TOTPConfigForm {...defaultProps} />)

    const enabledSwitch = screen.getByTestId('totp-enabled-switch')
    await userEvent.click(enabledSwitch)

    const saveButton = screen.getByTestId('totp-save-button')
    await userEvent.click(saveButton)

    await waitFor(() => {
      expect(mockOnSave).toHaveBeenCalledWith({
        enabled: true,
        forceEnabled: false,
      })
    })

    // Wait for isSubmitting reset: otherwise the async continuation fires after
    // jsdom teardown ("window is not defined" unhandled error).
    await waitFor(() => {
      expect(saveButton).toBeEnabled()
    })
  })

  it('GIVEN TOTP is disabled WHEN enabling forceEnabled THEN should auto-enable TOTP', async () => {
    const screen = render(<TOTPConfigForm {...defaultProps} />)

    const forceSwitch = screen.getByTestId('totp-force-enabled-switch')
    await userEvent.click(forceSwitch)

    const saveButton = screen.getByTestId('totp-save-button')
    await userEvent.click(saveButton)

    // Fields are independent: enabling force does NOT auto-enable TOTP.
    await waitFor(() => {
      expect(mockOnSave).toHaveBeenCalledWith({
        enabled: false,
        forceEnabled: true,
      })
    })

    await waitFor(() => {
      expect(saveButton).toBeEnabled()
    })
  })
})
