import { useAppForm, AppForm } from '@/components/ui/tanstack-form'
import type { z } from 'zod'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { ConfigSwitchField } from './config-switch-field'
import { useFormSubmit } from './use-form-submit'
import { m } from '@/paraglide/messages'

interface SingleSwitchConfigFormProps {
  /** Zod schema of the config values (a single `enabled` boolean). */
  schema: z.ZodType<{ enabled: boolean }>
  title: string
  description: string
  switchLabel: string
  switchDescription: string
  /**
   * Field/button id + data-testid prefix (`${idPrefix}-switch`,
   * `${idPrefix}-save-button`, `${idPrefix}-error`); tests and demo selectors
   * pin these ids, so changing a prefix is a demo-breaking change.
   */
  idPrefix: string
  initialConfig?: { enabled: boolean }
  onSave: (config: { enabled: boolean }) => Promise<void>
  isLoading?: boolean
  disabled?: boolean
}

export function SingleSwitchConfigForm({
  schema,
  title,
  description,
  switchLabel,
  switchDescription,
  idPrefix,
  initialConfig,
  onSave,
  isLoading,
  disabled,
}: SingleSwitchConfigFormProps) {
  const { handleSubmit: submitConfig, isSubmitting } = useFormSubmit(onSave)

  const form = useAppForm({
    schema,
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
        <CardTitle>{title}</CardTitle>
        <CardDescription>{description}</CardDescription>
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
                  id={idPrefix}
                  label={switchLabel}
                  description={switchDescription}
                  disabled={disabled}
                  errorTestId={`${idPrefix}-error`}
                />
              )}
            />

            <div className="flex justify-end">
              <Button
                type="submit"
                disabled={isLoading || isSubmitting || disabled}
                data-testid={`${idPrefix}-save-button`}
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
