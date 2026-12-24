import { useCallback, useState } from 'react'
import type { AttributeValuesMap } from '@/lib/schemas/user-attributes'

// Shared editable-values state (admin edit dialog + self-service form):
// editing a field clears that field's own error.
export function useAttributeValues(initial: AttributeValuesMap) {
  // Null prototype: "__proto__" is a legal attribute name; a plain literal's accessor
  // would make errors['__proto__'] return Object.prototype and crash the render.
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
