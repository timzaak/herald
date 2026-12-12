import { useCallback, useState } from 'react'
import type { AttributeValuesMap } from '@/lib/schemas/user-attributes'

/**
 * Shared editable-values state for the two attribute editors (admin edit
 * dialog, self-service profile form): the current values plus per-field
 * validation errors, where editing a field clears that field's own error.
 */
export function useAttributeValues(initial: AttributeValuesMap) {
  // Null prototype: attribute names are server data ("__proto__" is a legal
  // name) and the shared editor reads them by bracket access — a plain
  // literal's prototype accessor would make errors['__proto__'] and
  // values['__proto__'] return Object.prototype and crash the render.
  const [values, setValues] = useState<AttributeValuesMap>(initial)
  const [errors, setErrors] = useState<Record<string, string>>(Object.create(null))
  const handleChange = useCallback((name: string, next: string[]) => {
    setValues((current) => ({ ...current, [name]: next }))
    setErrors((current) => {
      if (!(name in current)) return current
      const nextErrors = { ...current }
      delete nextErrors[name]
      return nextErrors
    })
  }, [])
  return { values, setValues, errors, setErrors, handleChange }
}
