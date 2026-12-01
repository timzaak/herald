import { useAppForm, AppForm } from '@/components/ui/tanstack-form'
import {
  welcomeEmailConfigSchema,
  type WelcomeEmailConfigForm as WelcomeEmailConfigFormValues,
} from '@/lib/schemas/realm-config'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { ConfigSwitchField } from './config-switch-field'
import { useFormSubmit } from './use-form-submit'
import { m } from '@/paraglide/messages'

interface WelcomeEmailConfigFormProps {
  initialConfig?: WelcomeEmailConfigFormValues
  onSave: (config: WelcomeEmailConfigFormValues) => Promise<void>
  isLoading?: boolean
  disabled?: boolean
}

// US-WE-002: admin-realm-only switch. Sending is a best-effort server-side
// action with no delivery status, so this card exposes the switch only.
export function WelcomeEmailConfigForm({
  initialConfig,
  onSave,
  isLoading,
  disabled,
}: WelcomeEmailConfigFormProps) {
  const { handleSubmit: submitConfig, isSubmitting } = useFormSubmit(onSave)

  const form = useAppForm({
    schema: welcomeEmailConfigSchema,
    defaultValues: initialConfig ?? { enabled: false },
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
