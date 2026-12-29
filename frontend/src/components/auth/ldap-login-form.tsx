// Presentational LDAP form; the route owns the login mutation and post-login routing.

import { useForm } from '@tanstack/react-form'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { PasswordInput } from '@/components/ui/password-input'
import { Label } from '@/components/ui/label'
import { TurnstileWidget } from '@/components/auth/turnstile-widget'
import { AgreementLinks } from '@/components/legal/AgreementLinks'
import { m } from '@/paraglide/messages'
import { ldapLoginSchema } from '@/lib/schemas/common'
import { getFieldErrorMessage } from '@/lib/error-utils'
import { FieldError } from '@/components/shared/form-fields/field-error'
import { fieldErrorAriaProps } from '@/lib/form-utils'
import type { TurnstileStatusResponse } from '@/lib/api-generated'

export interface LdapLoginFormValues {
  username: string
  password: string
  turnstileToken?: string
}

export interface LdapLoginFormProps {
  realmId: string
  legalConsentEnabled: boolean
  isPending: boolean
  hasPartialOAuth?: boolean
  turnstileStatus?: TurnstileStatusResponse | null
  onSubmit: (values: LdapLoginFormValues) => void
  onBack: () => void
}

export function LdapLoginForm({
  realmId,
  legalConsentEnabled,
  isPending,
  hasPartialOAuth,
  turnstileStatus,
  onSubmit,
  onBack,
}: LdapLoginFormProps) {
  const form = useForm({
    defaultValues: { username: '', password: '', turnstileToken: '' },
    onSubmit: async ({ value }) => {
      onSubmit({
        username: value.username,
        password: value.password,
        turnstileToken: value.turnstileToken || undefined,
      })
    },
  })

  const submitDisabled = isPending || !!hasPartialOAuth

  return (
    <div className="space-y-4" data-testid="ldap-login-form">
      <div>
        <h3 className="font-semibold">{m['auth.ldap.title']()}</h3>
        <p className="text-sm text-muted-foreground">{m['auth.ldap.description']()}</p>
      </div>

      <form
        onSubmit={(e) => {
          e.preventDefault()
          form.handleSubmit()
        }}
        className="space-y-4"
      >
        <form.Field name="username" validators={{ onChange: ldapLoginSchema.shape.username }}>
          {(field) => (
            <div>
              <Label htmlFor="ldap-username">{m['auth.ldap.username_label']()}</Label>
              <Input
                id="ldap-username"
                type="text"
                autoComplete="username"
                value={field.state.value}
                onBlur={field.handleBlur}
                onChange={(e) => field.handleChange(e.target.value)}
                disabled={isPending}
                data-testid="ldap-username-input"
                {...fieldErrorAriaProps('ldap-username', field.state.meta.errors.length > 0)}
              />
              {field.state.meta.errors.length > 0 && (
                <FieldError
                  inputId="ldap-username"
                  message={getFieldErrorMessage(field.state.meta.errors[0])}
                />
              )}
            </div>
          )}
        </form.Field>

        <form.Field name="password" validators={{ onChange: ldapLoginSchema.shape.password }}>
          {(field) => (
            <div>
              <Label htmlFor="ldap-password">{m['auth.ldap.password_label']()}</Label>
              <PasswordInput
                id="ldap-password"
                autoComplete="current-password"
                value={field.state.value}
                onBlur={field.handleBlur}
                onChange={(e) => field.handleChange(e.target.value)}
                disabled={isPending}
                data-testid="ldap-password-input"
                {...fieldErrorAriaProps('ldap-password', field.state.meta.errors.length > 0)}
              />
              {field.state.meta.errors.length > 0 && (
                <FieldError
                  inputId="ldap-password"
                  message={getFieldErrorMessage(field.state.meta.errors[0])}
                />
              )}
            </div>
          )}
        </form.Field>

        {turnstileStatus?.enabled && turnstileStatus.siteKey && (
          <form.Field name="turnstileToken">
            {(field) => (
              <TurnstileWidget
                siteKey={turnstileStatus.siteKey || ''}
                onTokenChange={(token) => field.handleChange(token || '')}
                onError={(error) => console.error('Turnstile error:', error)}
              />
            )}
          </form.Field>
        )}

        <Button
          type="submit"
          disabled={submitDisabled}
          className="w-full"
          data-testid="ldap-submit-button"
        >
          {isPending ? m['auth.login.logging_in']() : m['auth.ldap.submit']()}
        </Button>

        {legalConsentEnabled && (
          <div
            className="pt-2 text-xs leading-relaxed text-muted-foreground"
            data-testid="ldap-consent-statement"
          >
            {m['auth.login.consent_statement']()}
            <AgreementLinks
              realmId={realmId}
              beforeText=" "
              linkClassName="text-primary hover:text-primary/80 underline underline-offset-2"
            />
          </div>
        )}
      </form>

      <Button
        type="button"
        variant="ghost"
        className="w-full"
        onClick={onBack}
        data-testid="ldap-back-button"
      >
        {m['auth.ldap.back']()}
      </Button>
    </div>
  )
}
