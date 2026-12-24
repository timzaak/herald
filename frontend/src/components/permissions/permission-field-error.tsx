import { getFieldErrorMessage } from '@/lib/form-utils'

interface PermissionFieldErrorProps {
  // eslint-disable-next-line @typescript-eslint/no-explicit-any -- shared wrapper over the repository's typed form instances (same as TextField)
  field: any
  // eslint-disable-next-line @typescript-eslint/no-explicit-any -- idem
  form: any
}

export function PermissionFieldError({ field, form }: PermissionFieldErrorProps) {
  return (field.state.meta.isTouched || form.state.isSubmitted) &&
    field.state.meta.errors.length > 0 ? (
    <p className="text-sm text-destructive" role="alert">
      {getFieldErrorMessage(field.state.meta)}
    </p>
  ) : null
}
