import { describe, it, expect, vi, beforeEach } from 'vitest'
import { render, screen, waitFor } from '@testing-library/react'
import { userEvent } from '@testing-library/user-event'
import { SingleSwitchConfigForm } from '../single-switch-config-form'
import { platformSignupConfigSchema } from '@/lib/schemas/realm-config'
import type { PlatformSignupConfigForm as PlatformSignupConfigFormData } from '@/lib/schemas/realm-config'
import { m } from '@/paraglide/messages'

// A missing config row must read as OFF (fail-closed) — the UI never fakes
// "enabled" from an absent row.
describe('platform-signup switch card', () => {
  const mockOnSave = vi.fn()
  const defaultProps = {
    schema: platformSignupConfigSchema,
    idPrefix: 'platform-signup',
    title: m['settings.platform_signup.title'](),
    description: m['settings.platform_signup.description'](),
    switchLabel: m['settings.platform_signup.enable_label'](),
    switchDescription: m['settings.platform_signup.enable_description'](),
    onSave: mockOnSave,
    isLoading: false,
  }

  beforeEach(() => {
    mockOnSave.mockClear()
  })

  it('GIVEN no initial config WHEN rendering THEN defaults the toggle to off (fail-closed, DEC-013)', async () => {
    render(<SingleSwitchConfigForm {...defaultProps} />)

    expect(screen.getByTestId('platform-signup-switch')).not.toBeChecked()
    expect(screen.getByTestId('platform-signup-save-button')).toBeInTheDocument()
  })

  it('GIVEN initial config enabled WHEN rendering THEN reflects the stored value', async () => {
    const initialConfig: PlatformSignupConfigFormData = { enabled: true }
    const screen = render(
      <SingleSwitchConfigForm {...defaultProps} initialConfig={initialConfig} />
    )

    expect(screen.getByTestId('platform-signup-switch')).toBeChecked()
  })

  it('GIVEN the toggle is flipped on WHEN submitting THEN calls onSave with enabled:true', async () => {
    mockOnSave.mockResolvedValue(undefined)
    const screen = render(<SingleSwitchConfigForm {...defaultProps} />)

    await userEvent.click(screen.getByTestId('platform-signup-switch'))
    await userEvent.click(screen.getByTestId('platform-signup-save-button'))

    await waitFor(() => {
      expect(mockOnSave).toHaveBeenCalledWith({ enabled: true })
    })
  })
})
