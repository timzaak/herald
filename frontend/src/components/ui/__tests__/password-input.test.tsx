import { describe, it, expect } from 'vitest'
import { render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { PasswordInput } from '../password-input'

// The eye toggle must reveal/re-mask on demand; screen readers must announce the state.
describe('PasswordInput', () => {
  it('GIVEN a password input WHEN the eye button is clicked THEN the typed password is revealed, and clicking again re-masks it', async () => {
    const user = userEvent.setup()
    render(<PasswordInput data-testid="pw" defaultValue="s3cret!" />)

    const input = screen.getByTestId('pw') as HTMLInputElement
    expect(input.type).toBe('password')

    await user.click(screen.getByTestId('pw-visibility-toggle'))
    expect(input.type).toBe('text')

    await user.click(screen.getByTestId('pw-visibility-toggle'))
    expect(input.type).toBe('password')
  })

  it('GIVEN the eye button WHEN inspecting accessibility attributes THEN its label and pressed state track the reveal state', async () => {
    const user = userEvent.setup()
    render(<PasswordInput data-testid="pw" />)

    const toggle = screen.getByTestId('pw-visibility-toggle')
    expect(toggle).toHaveAttribute('aria-label', 'Show password')
    expect(toggle).toHaveAttribute('aria-pressed', 'false')

    await user.click(toggle)
    expect(toggle).toHaveAttribute('aria-label', 'Hide password')
    expect(toggle).toHaveAttribute('aria-pressed', 'true')
  })

  it('GIVEN the eye button WHEN typing into the input THEN the button never submits the surrounding form', async () => {
    const user = userEvent.setup()
    render(
      <form onSubmit={() => expect.unreachable('toggle must not submit the form')}>
        <PasswordInput data-testid="pw" />
        <button type="submit">submit</button>
      </form>
    )

    await user.type(screen.getByTestId('pw'), 'hunter2')
    await user.click(screen.getByTestId('pw-visibility-toggle'))
    expect((screen.getByTestId('pw') as HTMLInputElement).value).toBe('hunter2')
  })

  // Keyboard users must reach the visibility toggle: pointer-only access
  // would leave them unable to verify the typed password (WCAG 2.1.1).
  it('GIVEN focus in the password field WHEN pressing Tab THEN the eye toggle is reachable before the next control (WCAG 2.1.1, DESIGN.md AA)', async () => {
    const user = userEvent.setup()
    render(
      <form>
        <PasswordInput data-testid="pw" />
        <button type="button">after</button>
      </form>
    )

    await user.tab()
    expect(screen.getByTestId('pw')).toHaveFocus()

    await user.tab()
    expect(screen.getByTestId('pw-visibility-toggle')).toHaveFocus()

    await user.tab()
    expect(screen.getByText('after')).toHaveFocus()
  })
})
