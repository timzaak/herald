import type { KeyboardEvent } from 'react'

interface ButtonKeyActivationOptions {
  enabled?: boolean
  ignoreNestedInteractive?: boolean
}

/**
 * Shared onKeyDown for role="button" containers (WCAG 2.1.1): activate
 * `onActivate` on Enter/Space. When the container nests real interactive
 * elements (e.g. row action buttons), pass `ignoreNestedInteractive` so
 * their keys do not re-trigger the container action.
 */
export function handleButtonKeyActivation(
  onActivate: () => void,
  { enabled = true, ignoreNestedInteractive = false }: ButtonKeyActivationOptions = {}
) {
  return (event: KeyboardEvent<HTMLElement>) => {
    if (!enabled) return
    if (
      ignoreNestedInteractive &&
      (event.target as HTMLElement).closest('button, a, input, select, textarea')
    ) {
      return
    }
    if (event.key === 'Enter' || event.key === ' ') {
      event.preventDefault()
      onActivate()
    }
  }
}
