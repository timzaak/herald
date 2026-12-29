/**
 * Shared field error renderer (WCAG 3.3.1 / 4.1.2): the error node carries a
 * stable id and role="alert". Pair it with `fieldErrorAriaProps` (lib/form-utils)
 * spread onto the input so screen readers announce the failure. The caller
 * decides WHEN the error shows (display timing differs between forms) — this
 * component only guarantees the ARIA wiring.
 */
export function FieldError({
  inputId,
  message,
  errorTestId,
}: {
  inputId: string
  message?: string
  errorTestId?: string
}) {
  if (!message) return null
  return (
    <p
      id={`${inputId}-error`}
      className="text-sm text-destructive mt-1"
      role="alert"
      data-testid={errorTestId}
    >
      {message}
    </p>
  )
}
