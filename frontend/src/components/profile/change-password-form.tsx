import { useAppForm, AppForm } from '@/components/ui/tanstack-form'
import { changePasswordSchema, type ChangePasswordFormData } from '@/lib/schemas/common'
import { changeUserPassword } from '@/lib/api-generated'
import { obtainReauthToken } from '@/lib/reauth-flow'
import { useFormMutation } from '@/hooks/use-form-mutation'
import { Button } from '@/components/ui/button'
import { PasswordField } from '@/components/shared/form-fields/password-field'
import { queryKeys } from '@/data/query-options'
import { m } from '@/paraglide/messages'

export function ChangePasswordForm() {
  const form = useAppForm({
    schema: changePasswordSchema,
    defaultValues: {
      oldPass: '',
      newPass: '',
      confirmPass: '',
    },
    onSubmit: async ({ value }) => {
      await mutate(value).catch(() => {})
    },
  })

  const { isSubmitting, mutate } = useFormMutation({
    mutationFn: async (data: ChangePasswordFormData) => {
      // High-risk op: single-use reauth ticket from the current password, then submit the change with it.
      const reauthToken = await obtainReauthToken('change_password', data.oldPass)
      const result = await changeUserPassword({
        body: { ...data, reauthToken },
      })
      if (result.error) throw result.error
      return result.data
    },
    getSuccessMessage: () => m['profile.password_changed_success'](),
    invalidateQueries: [queryKeys.profile()],
    onSuccess: () => {
      form.reset()
    },
  })

  return (
    <section>
      <h2 className="text-base font-semibold">{m['profile.change_password_title']()}</h2>
      <div className="mt-4 border-t border-border pt-4">
        <AppForm>
          <form
            onSubmit={(e) => {
              e.preventDefault()
              e.stopPropagation()
              form.handleSubmit()
            }}
            className="max-w-sm space-y-4"
          >
            <PasswordField
              form={form}
              name="oldPass"
              label={m['profile.current_password_label']()}
              dataTestId="change-password-old-input"
            />
            <PasswordField
              form={form}
              name="newPass"
              label={m['profile.new_password_label']()}
              dataTestId="change-password-new-input"
            />
            <PasswordField
              form={form}
              name="confirmPass"
              label={m['profile.confirm_password_label']()}
              dataTestId="change-password-confirm-input"
            />

            <Button
              type="submit"
              disabled={isSubmitting}
              data-testid="change-password-submit-button"
              className="h-11 w-full md:h-9 md:w-auto"
            >
              {isSubmitting ? m['profile.changing']() : m['profile.change_password_button']()}
            </Button>
          </form>
        </AppForm>
      </div>
    </section>
  )
}
