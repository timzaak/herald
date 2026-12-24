import { render } from 'vitest-browser-react'
import { userEvent } from '@testing-library/user-event'

export function TestWrapper({ children }: { children: React.ReactNode }) {
  return <>{children}</>
}

/**
 * Custom render with the shared wrapper.
 *
 * @example
 * const screen = await render(<MyComponent />, { wrapper: TestWrapper })
 */
export const customRender = async (ui: React.ReactNode) => {
  return render(ui)
}

/**
 * User event setup with `{ delay: null }`.
 *
 * @example
 * const user = setupUserEvent()
 */
export function setupUserEvent() {
  return userEvent.setup({ delay: null })
}

export const TEST_TIMEOUTS = {
  DEFAULT: 5000,
  SLOW_TEST: 10000,
  VERY_SLOW_TEST: 15000,
} as const
