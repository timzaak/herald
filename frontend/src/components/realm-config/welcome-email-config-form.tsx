import { useAppForm, AppForm } from '@/components/ui/tanstack-form'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { TextField } from '@/components/shared/form-fields/text-field'
import { ConfigSwitchField } from './config-switch-field'
import { useFormSubmit } from './use-form-submit'
import { m } from '@/paraglide/messages'
import {
  welcomeEmailConfigSchema,
  type WelcomeEmailConfigForm as WelcomeEmailConfigFormValues,
} from '@/lib/schemas/realm-config'

interface WelcomeEmailConfigFormProps {
  /**
   * Initial form values. Field/button ids (`welcome-email-switch`,
   * `welcome-email-reply-to-input`, `welcome-email-save-button`) are pinned by
   * tests and demo selectors, so renaming them is a demo-breaking change.
   */
  initialConfig?: WelcomeEmailConfigFormValues
  onSave: (config: WelcomeEmailConfigFormValues) => Promise<void>
  isLoading?: boolean
  disabled?: boolean
}

/**
 * Admin-realm welcome email card: the on/off switch plus the operator
 * Reply-To address. Not a `SingleSwitchConfigForm` consumer — the Reply-To
 * field makes it a two-field form.
 */
export function WelcomeEmailConfigForm({
  initialConfig,
  onSave,
  isLoading,
  disabled,
}: WelcomeEmailConfigFormProps) {
  const { handleSubmit: submitConfig, isSubmitting } = useFormSubmit(onSave)

  const form = useAppForm({
    schema: welcomeEmailConfigSchema,
    // A missing config row must read as OFF (fail-closed): the deployment
    // default ON is guaranteed by the backend seed row, never by the UI.
    defaultValues: initialConfig ?? { enabled: false, replyTo: '' },
    onSubmit: async ({ value }) => {
      try {
        await submitConfig(value)
      } catch {
        // useFormSubmit already logged; the parent's mutation onError toast
        // is the user-facing error surface.
      }
    },
  })

  return (
    <Card>
      <CardHeader>
        <CardTitle>{m['settings.welcome_email.title']()}</CardTitle>
        <CardDescription>{m['settings.welcome_email.description']()}</CardDescription>
      </CardHeader>
      <CardContent>
        <AppForm>
          <form
            onSubmit={(e) => {
              e.preventDefault()
              form.handleSubmit()
            }}
            className="space-y-4"
          >
            <form.Field
              name="enabled"
              children={(field) => (
                <ConfigSwitchField
                  field={field}
                  form={form}
                  id="welcome-email"
                  label={m['settings.welcome_email.enable_label']()}
                  description={m['settings.welcome_email.enable_description']()}
                  disabled={disabled}
                  errorTestId="welcome-email-error"
                />
              )}
            />

            <TextField
              form={form}
              name="replyTo"
              label={m['settings.welcome_email.reply_to_label']()}
              inputId="welcome-email-reply-to"
              dataTestId="welcome-email-reply-to-input"
              type="email"
              placeholder="ops@example.com"
              helpText={m['settings.welcome_email.reply_to_description']()}
              disabled={disabled}
              errorTestId="welcome-email-reply-to-error"
            />

            <div className="flex justify-end">
              <Button
                type="submit"
                disabled={isLoading || isSubmitting || disabled}
                data-testid="welcome-email-save-button"
              >
                {isSubmitting ? m['realm_config.saving']() : m['realm_config.save']()}
              </Button>
            </div>
          </form>
        </AppForm>
      </CardContent>
    </Card>
  )
}
