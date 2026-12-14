import { getFieldErrorMessage } from '@/lib/form-utils'

interface PermissionFieldErrorProps {
  // eslint-disable-next-line @typescript-eslint/no-explicit-any -- shared wrapper over the repository's typed form instances (same as TextField)
  field: any
  // eslint-disable-next-line @typescript-eslint/no-explicit-any -- idem
  form: any
}

/**
 * Error line shared by the create/edit permission dialogs' field blocks:
 * shown once the field is touched or the form was submitted, with
 * `role="alert"` so assistive tech announces it — same contract as the
 * shared TextField/TextareaField wrappers.
 */
export function PermissionFieldError({ field, form }: PermissionFieldErrorProps) {
  return (field.state.meta.isTouched || form.state.isSubmitted) &&
    field.state.meta.errors.length > 0 ? (
    <p className="text-sm text-destructive" role="alert">
      {getFieldErrorMessage(field.state.meta)}
    </p>
  ) : null
}
