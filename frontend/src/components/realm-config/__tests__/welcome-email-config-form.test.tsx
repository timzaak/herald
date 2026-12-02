import { describe, it, expect, vi, beforeEach } from 'vitest'
import { render, screen, waitFor } from '@testing-library/react'
import { userEvent } from '@testing-library/user-event'
import { SingleSwitchConfigForm } from '../single-switch-config-form'
import { welcomeEmailConfigSchema } from '@/lib/schemas/realm-config'
import type { WelcomeEmailConfigForm as WelcomeEmailConfigFormData } from '@/lib/schemas/realm-config'
import { m } from '@/paraglide/messages'

// US-WE-002: the admin-realm welcome email switch. A missing config row must
// read as OFF (fail-closed) — the deployment default ON is guaranteed by the
// backend seed row, never by the UI assuming it.
describe('welcome-email switch card', () => {
  const mockOnSave = vi.fn()
  const defaultProps = {
    schema: welcomeEmailConfigSchema,
    idPrefix: 'welcome-email',
    title: m['settings.welcome_email.title'](),
    description: m['settings.welcome_email.description'](),
    switchLabel: m['settings.welcome_email.enable_label'](),
    switchDescription: m['settings.welcome_email.enable_description'](),
    onSave: mockOnSave,
    isLoading: false,
  }

  beforeEach(() => {
    mockOnSave.mockClear()
  })

  it('GIVEN no initial config WHEN rendering THEN defaults the toggle to off (fail-closed: a missing row must not fake "enabled")', async () => {
    render(<SingleSwitchConfigForm {...defaultProps} />)

    expect(screen.getByTestId('welcome-email-switch')).not.toBeChecked()
    expect(screen.getByTestId('welcome-email-save-button')).toBeInTheDocument()
  })

  it('GIVEN initial config enabled WHEN rendering THEN reflects the stored value', async () => {
    const initialConfig: WelcomeEmailConfigFormData = { enabled: true }
    const screen = render(
      <SingleSwitchConfigForm {...defaultProps} initialConfig={initialConfig} />
    )

    expect(screen.getByTestId('welcome-email-switch')).toBeChecked()
  })

  it('GIVEN the toggle is flipped on WHEN submitting THEN calls onSave with enabled:true', async () => {
    mockOnSave.mockResolvedValue(undefined)
    const screen = render(<SingleSwitchConfigForm {...defaultProps} />)

    await userEvent.click(screen.getByTestId('welcome-email-switch'))
    await userEvent.click(screen.getByTestId('welcome-email-save-button'))

    await waitFor(() => {
      expect(mockOnSave).toHaveBeenCalledWith({ enabled: true })
    })
  })
})
