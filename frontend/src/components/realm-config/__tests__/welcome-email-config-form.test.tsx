import { describe, it, expect, vi, beforeEach } from 'vitest'
import { render, screen, waitFor } from '@testing-library/react'
import { userEvent } from '@testing-library/user-event'
import { WelcomeEmailConfigForm } from '../welcome-email-config-form'
import type { WelcomeEmailConfigForm as WelcomeEmailConfigFormData } from '@/lib/schemas/realm-config'
import { m } from '@/paraglide/messages'

// US-WE-002: the admin-realm welcome email card — the on/off switch plus the
// operator Reply-To address. A missing config row must read as OFF (fail-closed)
// — the deployment default ON is guaranteed by the backend seed row, never by
// the UI assuming it.
describe('welcome-email config card', () => {
  const mockOnSave = vi.fn()
  const defaultProps = {
    onSave: mockOnSave,
    isLoading: false,
  }

  beforeEach(() => {
    mockOnSave.mockClear()
  })

  it('GIVEN no initial config WHEN rendering THEN defaults the toggle to off with an empty Reply-To (fail-closed: a missing row must fake neither "enabled" nor a contact address)', async () => {
    render(<WelcomeEmailConfigForm {...defaultProps} />)

    expect(screen.getByTestId('welcome-email-switch')).not.toBeChecked()
    expect(screen.getByTestId('welcome-email-reply-to-input')).toHaveValue('')
    expect(screen.getByTestId('welcome-email-save-button')).toBeInTheDocument()
  })

  it('GIVEN a stored config WHEN rendering THEN reflects the stored switch and Reply-To', async () => {
    const initialConfig: WelcomeEmailConfigFormData = {
      enabled: true,
      replyTo: 'ops@example.test',
    }
    render(<WelcomeEmailConfigForm {...defaultProps} initialConfig={initialConfig} />)

    expect(screen.getByTestId('welcome-email-switch')).toBeChecked()
    expect(screen.getByTestId('welcome-email-reply-to-input')).toHaveValue('ops@example.test')
  })

  it('GIVEN the toggle is flipped on and a Reply-To typed WHEN submitting THEN calls onSave with both values', async () => {
    mockOnSave.mockResolvedValue(undefined)
    render(<WelcomeEmailConfigForm {...defaultProps} />)

    await userEvent.click(screen.getByTestId('welcome-email-switch'))
    await userEvent.type(screen.getByTestId('welcome-email-reply-to-input'), 'ops@example.test')
    await userEvent.click(screen.getByTestId('welcome-email-save-button'))

    await waitFor(() => {
      expect(mockOnSave).toHaveBeenCalledWith({ enabled: true, replyTo: 'ops@example.test' })
    })
  })

  it('GIVEN a malformed Reply-To WHEN submitting THEN blocks the save and names the field (an unparseable address is refused at the write boundary — stored anyway, it would fail every send and silently kill the reply channel)', async () => {
    render(<WelcomeEmailConfigForm {...defaultProps} />)

    await userEvent.type(screen.getByTestId('welcome-email-reply-to-input'), 'not-an-email')
    await userEvent.click(screen.getByTestId('welcome-email-save-button'))

    await waitFor(() => {
      expect(screen.getByTestId('welcome-email-reply-to-error')).toHaveTextContent(
        m['settings.welcome_email.reply_to_invalid']()
      )
    })
    expect(mockOnSave).not.toHaveBeenCalled()
  })

  it('GIVEN the Reply-To is left empty WHEN submitting THEN the save goes through (no address is a legal state: the mail then goes out without a Reply-To header)', async () => {
    mockOnSave.mockResolvedValue(undefined)
    render(<WelcomeEmailConfigForm {...defaultProps} />)

    await userEvent.click(screen.getByTestId('welcome-email-save-button'))

    await waitFor(() => {
      expect(mockOnSave).toHaveBeenCalledWith({ enabled: false, replyTo: '' })
    })
  })
})
