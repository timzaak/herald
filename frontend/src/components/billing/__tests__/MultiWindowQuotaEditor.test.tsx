import { fireEvent, render, screen } from '@testing-library/react'
import { userEvent } from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import { MultiWindowQuotaEditor, type MultiWindowQuotaEditorProps } from '../MultiWindowQuotaEditor'
import type { QuotaWindowInput } from '@/lib/api-generated/types.gen'

function windowSeconds(windowSeconds: number, limit: number): QuotaWindowInput {
  return { windowSeconds, limit }
}

function defaultProps(
  overrides: Partial<MultiWindowQuotaEditorProps> = {}
): MultiWindowQuotaEditorProps {
  return {
    value: [],
    onChange: vi.fn(),
    context: 'entitlement-mapping',
    ...overrides,
  }
}

// Pages trust the emitted QuotaWindowInput[] and persist it nearly verbatim: a lost
// row or silently-violated 8-window cap would corrupt stored quota config.
describe('MultiWindowQuotaEditor', () => {
  describe('rendering provided rows', () => {
    it('renders one row per provided window with stable index-based testid suffixes', () => {
      render(
        <MultiWindowQuotaEditor
          {...defaultProps({
            value: [windowSeconds(3600, 100), windowSeconds(86400, 50)],
          })}
        />
      )

      // Index-suffixed testids are relied on by downstream tests and Playwright.
      expect(screen.getByTestId('quota-window-row-0')).toBeInTheDocument()
      expect(screen.getByTestId('quota-window-length-row-0')).toBeInTheDocument()
      expect(screen.getByTestId('quota-window-unit-row-0')).toBeInTheDocument()
      expect(screen.getByTestId('quota-window-limit-row-0')).toBeInTheDocument()
      expect(screen.getByTestId('quota-window-delete-row-0')).toBeInTheDocument()

      expect(screen.getByTestId('quota-window-row-1')).toBeInTheDocument()
      expect(screen.getByTestId('quota-window-length-row-1')).toBeInTheDocument()
      expect(screen.getByTestId('quota-window-unit-row-1')).toBeInTheDocument()
      expect(screen.getByTestId('quota-window-limit-row-1')).toBeInTheDocument()
      expect(screen.getByTestId('quota-window-delete-row-1')).toBeInTheDocument()
    })

    it('shows the empty-state row and no window rows when value is empty', () => {
      render(<MultiWindowQuotaEditor {...defaultProps({ value: [] })} />)

      // Empty array = "no quota configured", visually distinct from a load failure.
      expect(screen.getByTestId('quota-window-empty-row')).toBeInTheDocument()
      expect(screen.queryByTestId('quota-window-row-0')).not.toBeInTheDocument()
    })
  })

  describe('adding windows', () => {
    it('appends a new {windowSeconds:3600, limit:0} row and emits the full next array', async () => {
      const onChange = vi.fn()
      const user = userEvent.setup()
      render(
        <MultiWindowQuotaEditor
          {...defaultProps({
            value: [windowSeconds(7200, 10)],
            onChange,
          })}
        />
      )

      await user.click(screen.getByTestId('quota-window-add-button'))

      expect(onChange).toHaveBeenCalledTimes(1)
      expect(onChange).toHaveBeenCalledWith([
        { windowSeconds: 7200, limit: 10 },
        { windowSeconds: 3600, limit: 0 },
      ])
    })
  })

  describe('removing windows', () => {
    it('deletes the targeted row and preserves the remaining rows verbatim', async () => {
      const onChange = vi.fn()
      const user = userEvent.setup()
      render(
        <MultiWindowQuotaEditor
          {...defaultProps({
            value: [windowSeconds(3600, 1), windowSeconds(7200, 2), windowSeconds(10800, 3)],
            onChange,
          })}
        />
      )

      await user.click(screen.getByTestId('quota-window-delete-row-1'))

      // Untouched windows must survive byte-for-byte; dropping/cloning corrupts quota.
      expect(onChange).toHaveBeenCalledWith([
        { windowSeconds: 3600, limit: 1 },
        { windowSeconds: 10800, limit: 3 },
      ])
    })
  })

  describe('field editing', () => {
    it('scales the length input by the active unit so windowSeconds stays absolute', () => {
      const onChange = vi.fn()
      render(
        <MultiWindowQuotaEditor
          {...defaultProps({
            // 3600s derives unit=hours, amount=1.
            value: [windowSeconds(3600, 0)],
            onChange,
          })}
        />
      )

      // Length input means "5 of the current unit" → 5*3600s; wire format is always seconds.
      fireEvent.change(screen.getByTestId('quota-window-length-row-0'), {
        target: { value: '5' },
      })

      expect(onChange).toHaveBeenCalledWith([{ windowSeconds: 18000, limit: 0 }])
    })

    it('switching unit keeps the length number stable and recomputes windowSeconds in the new unit', async () => {
      let current: QuotaWindowInput[] = [windowSeconds(86400, 0)]
      const onChange = vi.fn((next: QuotaWindowInput[]) => {
        current = next
      })
      const user = userEvent.setup()
      const { rerender } = render(
        <MultiWindowQuotaEditor
          {...defaultProps({
            // 86400s derives unit=days, amount=1.
            value: current,
            onChange,
          })}
        />
      )

      // Displayed number stays stable; windowSeconds recomputed in the new unit.
      // Radix Select needs real pointer events (userEvent, not fireEvent).
      await user.click(screen.getByTestId('quota-window-unit-row-0'))
      await user.click(await screen.findByRole('option', { name: 'hours' }))

      expect(onChange).toHaveBeenCalledWith([{ windowSeconds: 3600, limit: 0 }])
      rerender(<MultiWindowQuotaEditor {...defaultProps({ value: current, onChange })} />)
      expect(screen.getByTestId('quota-window-length-row-0')).toHaveValue(1)
    })

    it('emits limit as a non-negative integer', () => {
      const onChange = vi.fn()
      render(
        <MultiWindowQuotaEditor {...defaultProps({ value: [windowSeconds(3600, 5)], onChange })} />
      )

      fireEvent.change(screen.getByTestId('quota-window-limit-row-0'), {
        target: { value: '42' },
      })

      expect(onChange).toHaveBeenCalledWith([{ windowSeconds: 3600, limit: 42 }])
    })
  })

  describe('validation surfacing (error prop)', () => {
    // Pins the page-agnostic contract: the editor surfaces per-row errors, it does not own the save gate.

    it('marks the length input invalid and shows the inline message when error.windowSeconds is present', () => {
      render(
        <MultiWindowQuotaEditor
          {...defaultProps({
            value: [windowSeconds(0, 0)],
            error: { 0: { windowSeconds: 'Window length must be positive' } },
          })}
        />
      )

      const lengthInput = screen.getByTestId('quota-window-length-row-0')
      expect(lengthInput).toHaveAttribute('aria-invalid', 'true')
      // The inline message is the operator-visible signal (aria-invalid alone is invisible).
      expect(screen.getByText('Window length must be positive')).toBeInTheDocument()
    })

    it('marks the limit input invalid and shows the inline message when error.limit is present', () => {
      render(
        <MultiWindowQuotaEditor
          {...defaultProps({
            value: [windowSeconds(3600, -1)],
            error: { 0: { limit: 'Limit must be at least 0' } },
          })}
        />
      )

      const limitInput = screen.getByTestId('quota-window-limit-row-0')
      expect(limitInput).toHaveAttribute('aria-invalid', 'true')
      expect(screen.getByText('Limit must be at least 0')).toBeInTheDocument()
    })

    it('does not mark inputs invalid when no error is supplied for that row', () => {
      render(<MultiWindowQuotaEditor {...defaultProps({ value: [windowSeconds(3600, 5)] })} />)

      expect(screen.getByTestId('quota-window-length-row-0')).toHaveAttribute(
        'aria-invalid',
        'false'
      )
      expect(screen.getByTestId('quota-window-limit-row-0')).toHaveAttribute(
        'aria-invalid',
        'false'
      )
      expect(screen.queryByText('Window length must be positive')).not.toBeInTheDocument()
      expect(screen.queryByText('Limit must be at least 0')).not.toBeInTheDocument()
    })
  })

  describe('8-window ceiling', () => {
    // UI cap must match the quotaWindowsSchema wire cap exactly, or saves get confusingly rejected.

    function eightWindows(): QuotaWindowInput[] {
      return Array.from({ length: 8 }, (_, i) => windowSeconds(3600 * (i + 1), i * 10))
    }

    it('disables the add button and shows the window-cap badge once 8 windows exist', () => {
      render(<MultiWindowQuotaEditor {...defaultProps({ value: eightWindows() })} />)

      expect(screen.getByTestId('quota-window-add-button')).toBeDisabled()
      expect(screen.getByTestId('quota-window-window-cap')).toBeInTheDocument()
    })

    it('re-enables add after a row is removed below the cap', () => {
      const eight = eightWindows()
      const onChange = vi.fn()
      const { rerender } = render(
        <MultiWindowQuotaEditor {...defaultProps({ value: eight, onChange })} />
      )
      expect(screen.getByTestId('quota-window-add-button')).toBeDisabled()

      // Re-render the SAME mounted editor (two renders would collide on shared testids).
      const nextValue = eight.slice(0, 7)
      rerender(<MultiWindowQuotaEditor {...defaultProps({ value: nextValue, onChange })} />)

      expect(screen.getByTestId('quota-window-add-button')).toBeEnabled()
      expect(screen.queryByTestId('quota-window-window-cap')).not.toBeInTheDocument()
    })
  })

  describe('context and testIdPrefix', () => {
    it('renders the entitlement-mapping impact message by default', async () => {
      const user = userEvent.setup()
      render(
        <MultiWindowQuotaEditor
          {...defaultProps({
            value: [],
            context: 'entitlement-mapping',
          })}
        />
      )

      await user.hover(screen.getByTestId('quota-window-impact-tooltip'))
      expect(await screen.findByTestId('quota-window-impact-tooltip-content')).toHaveTextContent(
        /future granted quota/i
      )
    })

    it('renders the realm-default impact message and a custom testid prefix', async () => {
      const user = userEvent.setup()
      render(
        <MultiWindowQuotaEditor
          {...defaultProps({
            value: [windowSeconds(3600, 1)],
            context: 'realm-default',
            testIdPrefix: 'default-quota',
          })}
        />
      )

      expect(screen.getByTestId('default-quota-editor')).toBeInTheDocument()
      expect(screen.getByTestId('default-quota-length-row-0')).toBeInTheDocument()
      expect(screen.getByTestId('default-quota-add-button')).toBeInTheDocument()
      await user.hover(screen.getByTestId('default-quota-impact-tooltip'))
      expect(await screen.findByTestId('default-quota-impact-tooltip-content')).toHaveTextContent(
        /new registered users/i
      )
    })
  })

  describe('payload shape', () => {
    it('every emitted onChange entry is exactly {windowSeconds:number, limit:number}', async () => {
      const onChange = vi.fn()
      const user = userEvent.setup()
      render(<MultiWindowQuotaEditor {...defaultProps({ value: [], onChange })} />)

      await user.click(screen.getByTestId('quota-window-add-button'))

      const emitted = onChange.mock.calls[0][0] as QuotaWindowInput[]
      expect(emitted).toHaveLength(1)
      expect(Object.keys(emitted[0]).sort()).toEqual(['limit', 'windowSeconds'])
      expect(typeof emitted[0].windowSeconds).toBe('number')
      expect(typeof emitted[0].limit).toBe('number')
    })
  })
})
