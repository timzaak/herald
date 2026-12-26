import { useAppForm, AppForm } from '@/components/ui/tanstack-form'
import { z } from 'zod'
import { useState } from 'react'
import { Link } from '@tanstack/react-router'
import { toast } from 'sonner'
import { FIRST_PARTY_CLIENT_ID } from '@/lib/auth-utils'
import { ensureHeraldClient } from '@/lib/herald-client'
import { DEFAULT_PASSWORD_CONFIG } from '@/lib/password-strength'
import { getErrorMessage, resolveApiError } from '@/lib/error-utils'
import { useFormMutation } from '@/hooks/use-form-mutation'
import { PasswordStrengthMeter } from './password-strength-meter'
import { TurnstileWidget } from './turnstile-widget'
import { AgreementLinks } from '@/components/legal/AgreementLinks'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { PasswordInput } from '@/components/ui/password-input'
import { Label } from '@/components/ui/label'
import { getFieldErrorMessage } from '@/lib/form-utils'
import { emailSchema, passwordSchema } from '@/lib/schemas/common'
import { TextField } from '@/components/shared/form-fields/text-field'
import { PasswordField } from '@/components/shared/form-fields/password-field'
import { useQuery } from '@tanstack/react-query'
import { useMemo } from 'react'
import { queryKeys, turnstileStatusQueryOptions } from '@/data/query-options'
import { m } from '@/paraglide/messages'
import { nicknameFieldSchema } from '@/lib/schemas/nickname'

type RegisterFormData = {
  email: string
  password: string
  confirmPassword: string
  nickname: string
  turnstileToken?: string
  consent: boolean
}

// Consent refinement only applies when the realm collects consent; gate-off realms submit consent=false.
const buildRegisterSchema = (consentRequired: boolean) =>
  z
    .object({
      email: emailSchema,
      password: passwordSchema,
      confirmPassword: z.string().min(1, m['auth.confirm_password_required']()),
      nickname: nicknameFieldSchema,
      turnstileToken: z.string().optional(),
      consent: z.boolean(),
    })
    .refine((data) => data.password === data.confirmPassword, {
      message: m['auth.passwords_dont_match'](),
      path: ['confirmPassword'],
    })
    .refine((data) => !consentRequired || data.consent, {
      message: m['auth.register.consent_required'](),
      path: ['consent'],
    })

interface RegisterFormProps {
  realmId: string
  legalConsentEnabled: boolean
  onSuccess: (verificationRequired: boolean) => void
  loginPath: string
  forgotPasswordPath: string
}

export function RegisterForm({
  realmId,
  legalConsentEnabled,
  onSuccess,
  loginPath,
  forgotPasswordPath,
}: RegisterFormProps) {
  const { data: turnstileStatus, isLoading: loadingTurnstile } = useQuery(
    turnstileStatusQueryOptions(realmId)
  )

  // 409 = email already registered; show recovery links instead of a raw toast.
  const [emailExists, setEmailExists] = useState(false)

  const { isSubmitting, mutate } = useFormMutation({
    mutationFn: async (data: RegisterFormData) => {
      const herald = ensureHeraldClient(realmId)
      herald.tokens.bindClientId(FIRST_PARTY_CLIENT_ID)
      return herald.register({
        email: data.email,
        password: data.password,
        nickname: data.nickname,
        ...(data.turnstileToken ? { turnstileToken: data.turnstileToken } : {}),
      })
    },
    getSuccessMessage: (data) => data.message || m['auth.register.registration_successful'](),
    invalidateQueries: [queryKeys.usersList(realmId)],
    onSuccess: (data) => onSuccess?.(data.verificationRequired),
    onError: (error) => {
      if (resolveApiError(error).status === 409) {
        setEmailExists(true)
        return
      }
      toast.error(getErrorMessage(error))
    },
  })

  const form = useAppForm({
    schema: useMemo(() => buildRegisterSchema(legalConsentEnabled), [legalConsentEnabled]),
    defaultValues: {
      email: '',
      password: '',
      confirmPassword: '',
      nickname: '',
      turnstileToken: undefined,
      consent: false,
    },
    onSubmit: async ({ value }) => {
      setEmailExists(false)
      // mutateAsync re-throws after onError; swallow so the form promise doesn't reject unhandled.
      await mutate(value).catch(() => {})
    },
  })

  return (
    <AppForm>
      <form
        onSubmit={(e) => {
          e.preventDefault()
          e.stopPropagation()
          form.handleSubmit()
        }}
        className="space-y-4"
      >
        {emailExists && (
          <div
            className="p-3 bg-warning/10 border border-warning/20 rounded text-sm"
            data-testid="register-email-exists-message"
          >
            <span className="text-warning">{m['auth.register.email_already_registered']()}</span>{' '}
            <Link
              to={loginPath}
              className="font-medium text-primary hover:text-primary/80"
              data-testid="register-email-exists-login-link"
            >
              {m['auth.register.login_link']()}
            </Link>
            <span className="mx-1 text-muted-foreground">·</span>
            <Link
              to={forgotPasswordPath}
              className="font-medium text-primary hover:text-primary/80"
              data-testid="register-email-exists-forgot-link"
            >
              {m['auth.forgot_password.forgot_link']()}
            </Link>
          </div>
        )}
        <TextField
          form={form}
          name="email"
          label={m['auth.verify_email.email_label']()}
          type="email"
          dataTestId="register-email-input"
          disabled={isSubmitting}
        />
        <TextField
          form={form}
          name="nickname"
          label={m['auth.register.nickname_label']()}
          dataTestId="register-nickname-input"
          disabled={isSubmitting}
        />

        <form.Field name="password">
          {(field) => {
            const hasError =
              (field.state.meta.isTouched || form.state.isSubmitted) &&
              field.state.meta.errors.length > 0
            return (
              <div className="space-y-2">
                <Label htmlFor="password">{m['auth.register.password_label']()}</Label>
                <PasswordInput
                  id="password"
                  value={field.state.value ?? ''}
                  onChange={(e) => field.handleChange(e.target.value)}
                  disabled={isSubmitting}
                  data-testid="register-password-input"
                  aria-invalid={hasError || undefined}
                  aria-describedby={hasError ? 'password-error' : undefined}
                />
                {hasError && (
                  <p id="password-error" className="text-sm text-destructive" role="alert">
                    {getFieldErrorMessage(field.state.meta)}
                  </p>
                )}
                <PasswordStrengthMeter
                  password={field.state.value ?? ''}
                  config={DEFAULT_PASSWORD_CONFIG}
                />
              </div>
            )
          }}
        </form.Field>

        <PasswordField
          form={form}
          name="confirmPassword"
          label={m['auth.register.confirm_password_label']()}
          dataTestId="register-confirm-password-input"
          disabled={isSubmitting}
        />

        {!loadingTurnstile && turnstileStatus?.enabled && (
          <form.Field name="turnstileToken">
            {(field) => (
              <div className="space-y-2">
                <Label>{m['auth.register.security_verification']()}</Label>
                <TurnstileWidget
                  siteKey={turnstileStatus.siteKey || ''}
                  onTokenChange={(token) => field.handleChange(token || '')}
                  onError={(error) => {
                    // No FieldApi setError: leaving the field empty makes validation fail.
                    console.error('Turnstile error:', error)
                  }}
                />
                {(field.state.meta.isTouched || form.state.isSubmitted) &&
                  field.state.meta.errors.length > 0 && (
                    <p className="text-sm text-destructive" role="alert">
                      {getFieldErrorMessage(field.state.meta)}
                    </p>
                  )}
              </div>
            )}
          </form.Field>
        )}

        {legalConsentEnabled && (
          <form.Field name="consent">
            {(field) => {
              const hasError =
                (field.state.meta.isTouched || form.state.isSubmitted) &&
                field.state.meta.errors.length > 0
              return (
                <div className="space-y-2">
                  <div className="flex items-start gap-2">
                    <Checkbox
                      id="consent"
                      checked={field.state.value}
                      onCheckedChange={(checked) => field.handleChange(checked === true)}
                      disabled={isSubmitting}
                      data-testid="register-consent-checkbox"
                      aria-invalid={hasError || undefined}
                      aria-describedby={hasError ? 'consent-error' : undefined}
                    />
                    <Label htmlFor="consent" className="text-sm font-normal leading-relaxed">
                      {m['auth.register.consent_label_prefix']()}
                      <AgreementLinks
                        realmId={realmId}
                        beforeText=" "
                        linkClassName="text-primary hover:text-primary/80 underline underline-offset-2"
                      />
                    </Label>
                  </div>
                  {hasError && (
                    <p
                      id="consent-error"
                      className="text-sm text-destructive"
                      role="alert"
                      data-testid="register-consent-error"
                    >
                      {getFieldErrorMessage(field.state.meta)}
                    </p>
                  )}
                </div>
              )
            }}
          </form.Field>
        )}
        <Button
          type="submit"
          data-testid="register-submit-button"
          disabled={isSubmitting}
          className="h-11 w-full"
        >
          {isSubmitting ? m['auth.register.registering']() : m['auth.register.submit']()}
        </Button>
      </form>
    </AppForm>
  )
}
