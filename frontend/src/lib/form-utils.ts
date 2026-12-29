import { z } from 'zod'

type FormFieldError = string | { _errors: string[] } | { message?: string }

export function isFormError(error: unknown): error is FormFieldError {
  if (typeof error === 'string') return true
  if (typeof error === 'object' && error !== null) {
    if ('message' in error && typeof error.message === 'string') return true
    if ('_errors' in error) {
      const err = error as Record<string, unknown>
      return Array.isArray(err._errors)
    }
  }
  return false
}

/** True when the field should render its error (touched or submitted, with errors). */
export function hasFieldError(
  meta: { isTouched?: boolean; errors?: unknown[] },
  isSubmitted = false
): boolean {
  return Boolean((meta.isTouched || isSubmitted) && meta.errors && meta.errors.length > 0)
}

/**
 * Spread onto the input a shared FieldError (components/shared/form-fields)
 * is describing, so aria-describedby points at the error node with role="alert".
 */
export function fieldErrorAriaProps(inputId: string, showError: boolean) {
  return {
    'aria-invalid': showError || undefined,
    'aria-describedby': showError ? `${inputId}-error` : undefined,
  }
}

export function getFieldErrorMessage(meta: { errors?: unknown[] }): string | undefined {
  if (!meta.errors || meta.errors.length === 0) {
    return undefined
  }

  const error = meta.errors[0]

  if (!isFormError(error)) {
    return 'Validation error'
  }

  if (typeof error === 'string') {
    return error
  }

  if ('message' in error && error.message) {
    return error.message
  }

  if ('_errors' in error && error._errors.length > 0) {
    return error._errors[0]
  }

  return 'Validation error'
}

export function optionalStringEnum<T extends z.ZodType>(enumSchema: T) {
  return z.preprocess((val) => (val === '' ? undefined : val), enumSchema.optional())
}

export function getFieldValueAsString(value: unknown): string {
  if (value === null || value === undefined) return ''
  if (typeof value === 'string') return value
  return String(value)
}

export function getFieldValueAsNumber(value: unknown, defaultValue: number = 0): number {
  if (value === null || value === undefined) return defaultValue
  if (typeof value === 'number') return value
  const num = Number(value)
  return isNaN(num) ? defaultValue : num
}

export function getFieldValueAsStringArray(value: unknown): string[] {
  if (Array.isArray(value)) return value as string[]
  return []
}

export function requireFieldOnCreate<T extends string>(
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  form: { setFieldMeta: (name: T, updater: (meta: any) => any) => void },
  isEditing: boolean,
  fieldName: T,
  value: string | undefined | null,
  errorMessage: string
): boolean {
  if (!isEditing && !value) {
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    form.setFieldMeta(fieldName, (meta: any) => ({
      ...meta,
      errorMap: { onSubmit: errorMessage },
    }))
    return false
  }
  return true
}
