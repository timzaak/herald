import { useState } from 'react'

// Tracks in-flight submit state; logs then re-throws for the caller to surface.
// Duplicate-submission guards are intentionally omitted: every config form
// disables its submit button while isSubmitting, so those guards were unreachable.
export function useFormSubmit<T>(onSave: (values: T) => Promise<void>) {
  const [isSubmitting, setIsSubmitting] = useState(false)

  async function handleSubmit(values: T) {
    setIsSubmitting(true)
    try {
      await onSave(values)
    } catch (error) {
      console.error('Failed to save configuration:', error)
      throw error
    } finally {
      setIsSubmitting(false)
    }
  }

  return { handleSubmit, isSubmitting }
}
