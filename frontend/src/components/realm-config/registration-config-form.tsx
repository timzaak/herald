import React from 'react'
import { useAppForm, AppForm } from '@/components/ui/tanstack-form'
import {
  registrationConfigSchema,
  type RegistrationConfigForm as RegistrationConfigFormValues,
} from '@/lib/schemas/realm-config'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { ConfigSwitchField } from './config-switch-field'
import { useFormSubmit } from './use-form-submit'
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from '@/components/ui/alert-dialog'
import { m } from '@/paraglide/messages'

interface RegistrationConfigFormProps {
  initialConfig?: RegistrationConfigFormValues
  onSave: (config: RegistrationConfigFormValues) => Promise<void>
  isLoading?: boolean
  disabled?: boolean
  emailConfigured?: boolean
  // True while any agreement rides the platform default template; enabling registration
  // then intercepts the save with a reminder. Undefined fails open.
  agreementsUsingDefault?: boolean
  onGoToLegal?: () => void
}

export function RegistrationConfigForm({
  initialConfig,
  onSave,
  isLoading,
  disabled,
  emailConfigured = true,
  agreementsUsingDefault,
  onGoToLegal,
}: RegistrationConfigFormProps) {
  const { handleSubmit: submitConfig, isSubmitting } = useFormSubmit(onSave)
  // Validated values parked behind the reminder dialog; confirm drains them into onSave.
  const [pendingEnable, setPendingEnable] = React.useState<RegistrationConfigFormValues | null>(
    null
  )

  const form = useAppForm({
    schema: registrationConfigSchema,
    defaultValues: initialConfig || {
      enabled: true,
      requireEmailVerification: true,
    },
    onSubmit: async ({ value }) => {
      // Remind only on the disabled→enabled transition so routine saves on an
      // already-open realm don't nag; confirmable advice, not a hard gate.
      const wasEnabled = initialConfig?.enabled ?? false
      if (value.enabled && !wasEnabled && (agreementsUsingDefault ?? true)) {
        setPendingEnable(value)
        return
      }
      try {
        await submitConfig(value)
      } catch {
        // useFormSubmit already logged; the parent's mutation onError toast is the user-facing surface.
      }
    },
  })

  return (
    <Card>
      <CardHeader>
        <CardTitle>{m['realm_config.registration_title']()}</CardTitle>
        <CardDescription>{m['realm_config.registration_description']()}</CardDescription>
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
                  id="reg-enabled"
                  label={m['realm_config.registration_enable_label']()}
                  description={m['realm_config.registration_enable_description']()}
                  disabled={disabled}
                  errorTestId="reg-enabled-error"
                />
              )}
            />

            <form.Field
              name="requireEmailVerification"
              children={(field) => (
                <ConfigSwitchField
                  field={field}
                  form={form}
                  id="reg-require-email"
                  label={m['realm_config.registration_email_verify_label']()}
                  description={m['realm_config.registration_email_verify_description']()}
                  checked={emailConfigured ? field.state.value : false}
                  disabled={disabled || !emailConfigured}
                  switchTooltip={
                    !emailConfigured
                      ? m['realm_config.registration_email_not_configured']()
                      : undefined
                  }
                  errorTestId="reg-require-email-error"
                />
              )}
            />

            <div className="flex justify-end">
              <Button
                type="submit"
                disabled={isLoading || isSubmitting || disabled}
                data-testid="reg-save-button"
              >
                {isSubmitting ? m['realm_config.saving']() : m['realm_config.save']()}
              </Button>
            </div>
          </form>
        </AppForm>

        {/* Agreements reminder: cancel drops the unsaved switch state and optionally jumps to the legal tab. */}
        <AlertDialog
          open={pendingEnable !== null}
          onOpenChange={(open) => {
            if (!open) setPendingEnable(null)
          }}
        >
          <AlertDialogContent>
            <AlertDialogHeader>
              <AlertDialogTitle data-testid="reg-agreement-dialog-title">
                {m['realm_config.registration_agreement_dialog_title']()}
              </AlertDialogTitle>
              <AlertDialogDescription data-testid="reg-agreement-dialog-description">
                {m['realm_config.registration_agreement_dialog_description']()}
              </AlertDialogDescription>
            </AlertDialogHeader>
            <AlertDialogFooter>
              <AlertDialogCancel
                onClick={() => onGoToLegal?.()}
                disabled={isSubmitting}
                data-testid="reg-agreement-dialog-go-legal"
              >
                {onGoToLegal
                  ? m['realm_config.registration_agreement_dialog_go_legal']()
                  : m['common.cancel']()}
              </AlertDialogCancel>
              <AlertDialogAction
                onClick={() => {
                  // Auto-close clears pendingEnable via onOpenChange; capture it first.
                  const value = pendingEnable
                  if (value) void submitConfig(value).catch(() => {})
                }}
                disabled={isSubmitting}
                data-testid="reg-agreement-dialog-confirm"
              >
                {m['realm_config.registration_agreement_dialog_enable_anyway']()}
              </AlertDialogAction>
            </AlertDialogFooter>
          </AlertDialogContent>
        </AlertDialog>
      </CardContent>
    </Card>
  )
}
