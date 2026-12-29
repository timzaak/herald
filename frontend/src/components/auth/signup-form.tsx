import { useMemo } from 'react'
import { useStore } from '@tanstack/react-form'
import { useQuery, useMutation } from '@tanstack/react-query'
import { toast } from 'sonner'
import { useAppForm, AppForm } from '@/components/ui/tanstack-form'
import { signup, sendEmailCode } from '@/lib/api-generated'
import type { SignupRequest } from '@/lib/api-generated'
import { completeSignup } from '@/lib/auth-utils'
import { ADMIN_REALM_ID, ADMIN_WEB_CONSOLE_CLIENT_ID } from '@/lib/constants/auth-constants'
import { DEFAULT_PASSWORD_CONFIG } from '@/lib/password-strength'
import { useFormMutation } from '@/hooks/use-form-mutation'
import { useCountdown } from '@/hooks/use-countdown'
import { PasswordStrengthMeter } from './password-strength-meter'
import { TurnstileWidget } from './turnstile-widget'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { PasswordInput } from '@/components/ui/password-input'
import { Label } from '@/components/ui/label'
import { getFieldErrorMessage, hasFieldError } from '@/lib/form-utils'
import { getErrorMessage } from '@/lib/error-utils'
import { TextField } from '@/components/shared/form-fields/text-field'
import { FieldError } from '@/components/shared/form-fields/field-error'
import { fieldErrorAriaProps } from '@/lib/form-utils'
import {
  queryKeys,
  turnstileStatusQueryOptions,
  signupStatusQueryOptions,
} from '@/data/query-options'
import { m } from '@/paraglide/messages'
import {
  createSignupSchema,
  signupEmailSchema,
  type SignupFormValues,
} from '@/lib/schemas/realm-signup'

// Self-service signup is an admin-realm-only public entry (DEC-001): all API calls
// are fixed to the admin realm, and Turnstile targets the admin-web-console Client App (DEC-008).

// Client-side guard (60s); the backend's own limiter is 1 request / 120s per IP and mailbox.
const EMAIL_CODE_COUNTDOWN_SECONDS = 60

interface SignupFormProps {
  /** Called after the new realm's session is hydrated, with the redirect path. */
  onSuccess: (redirectPath: string, realmId: string) => void
}

export function SignupForm({ onSuccess }: SignupFormProps) {
  const { data: turnstileStatus, isLoading: loadingTurnstile } = useQuery(
    turnstileStatusQueryOptions(ADMIN_REALM_ID, ADMIN_WEB_CONSOLE_CLIENT_ID)
  )

  // Mailbox code required per admin-realm registration config; fail-open false when no mail channel.
  const { data: signupStatus } = useQuery(signupStatusQueryOptions(ADMIN_REALM_ID))
  const emailVerificationRequired = signupStatus?.emailVerificationRequired === true

  const { isSubmitting, mutate } = useFormMutation({
    mutationFn: async (data: SignupFormValues) => {
      const apiData: SignupRequest = {
        realmName: data.realmName,
        realmSlug: data.realmSlug || null,
        email: data.email,
        password: data.password,
        turnstileToken: data.turnstileToken || null,
        emailVerificationCode: data.emailVerificationCode || null,
      }
      const { data: result, error } = await signup({
        path: { realmId: ADMIN_REALM_ID },
        body: apiData,
        throwOnError: false,
      })
      if (error) {
        throw error
      }
      if (!result) {
        throw new Error('No data in response')
      }
      return result
    },
    getSuccessMessage: () => m['auth.signup.success_title'](),
    invalidateQueries: [queryKeys.realmsList()],
    onSuccess: async (data) => {
      // Signup issues a first-party token set for the NEW realm (DEC-012).
      try {
        const { redirectPath } = await completeSignup(
          data.realmId,
          { accessToken: data.accessToken, refreshToken: data.refreshToken },
          ADMIN_WEB_CONSOLE_CLIENT_ID
        )
        onSuccess(redirectPath, data.realmId)
      } catch (error) {
        // Hydration failed after realm creation; completeSignup already tore down the partial session.
        toast.error(getErrorMessage(error) || m['auth.signup.error_loading']())
      }
    },
  })

  // Rebuild only when the flag flips: countdown ticks/typing must not change validator identity.
  const signupSchema = useMemo(
    () => createSignupSchema(emailVerificationRequired),
    [emailVerificationRequired]
  )

  const form = useAppForm({
    schema: signupSchema,
    defaultValues: {
      realmName: '',
      realmSlug: '',
      email: '',
      password: '',
      turnstileToken: undefined,
      emailVerificationCode: '',
    },
    onSubmit: async ({ value }) => {
      // mutateAsync re-throws after onError; swallow so the form promise doesn't reject unhandled.
      await mutate(value).catch(() => {})
    },
  })

  // Declared before the hook below closes over `startCountdown` (react-hooks/immutability rule).
  const { countdown, startCountdown } = useCountdown()

  const sendCodeMutation = useMutation({
    mutationFn: async (email: string) => {
      const { data, error } = await sendEmailCode({
        path: { realmId: ADMIN_REALM_ID },
        body: { email },
        throwOnError: false,
      })
      if (error) {
        throw error
      }
      return data
    },
    onSuccess: () => {
      toast.success(m['auth.signup.email_code_sent']())
      startCountdown(EMAIL_CODE_COUNTDOWN_SECONDS)
    },
    onError: (error) => {
      toast.error(getErrorMessage(error))
    },
  })

  const email = useStore(form.store, (state) => state.values.email)
  const emailValid = signupEmailSchema.safeParse(email).success
  const sendCodeDisabled =
    !emailValid || sendCodeMutation.isPending || countdown !== null || isSubmitting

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
        <TextField
          form={form}
          name="realmName"
          label={m['auth.signup.realm_name_label']()}
          dataTestId="signup-realm-name-input"
          disabled={isSubmitting}
        />

        <TextField
          form={form}
          name="realmSlug"
          label={m['auth.signup.realm_slug_label']()}
          placeholder={m['auth.signup.realm_slug_optional']()}
          dataTestId="signup-realm-slug-input"
          disabled={isSubmitting}
        />

        <TextField
          form={form}
          name="email"
          label={m['auth.signup.email_label']()}
          type="email"
          dataTestId="signup-email-input"
          disabled={isSubmitting}
        />

        {emailVerificationRequired && (
          <form.Field name="emailVerificationCode">
            {(field) => (
              <div className="space-y-2">
                <Label htmlFor="signup-email-code">{m['auth.signup.email_code_label']()}</Label>
                <div className="flex gap-2">
                  <Input
                    id="signup-email-code"
                    type="text"
                    inputMode="numeric"
                    autoComplete="one-time-code"
                    maxLength={6}
                    placeholder={m['auth.signup.email_code_placeholder']()}
                    value={field.state.value ?? ''}
                    onChange={(e) => field.handleChange(e.target.value)}
                    disabled={isSubmitting}
                    data-testid="signup-email-code-input"
                    className="flex-1"
                    {...fieldErrorAriaProps(
                      'signup-email-code',
                      hasFieldError(field.state.meta, form.state.isSubmitted)
                    )}
                  />
                  <Button
                    type="button"
                    variant="outline"
                    disabled={sendCodeDisabled}
                    onClick={() => sendCodeMutation.mutate(email)}
                    data-testid="signup-send-email-code-button"
                  >
                    {sendCodeMutation.isPending
                      ? m['auth.signup.email_code_sending']()
                      : countdown !== null
                        ? m['auth.signup.email_code_resend_in']({ countdown })
                        : m['auth.signup.email_code_send']()}
                  </Button>
                </div>
                {(field.state.meta.isTouched || form.state.isSubmitted) &&
                  field.state.meta.errors.length > 0 && (
                    <FieldError
                      inputId="signup-email-code"
                      message={getFieldErrorMessage(field.state.meta)}
                    />
                  )}
              </div>
            )}
          </form.Field>
        )}

        <form.Field name="password">
          {(field) => (
            <div className="space-y-2">
              <Label htmlFor="signup-password">{m['auth.signup.password_label']()}</Label>
              <PasswordInput
                id="signup-password"
                value={field.state.value ?? ''}
                onChange={(e) => field.handleChange(e.target.value)}
                disabled={isSubmitting}
                data-testid="signup-password-input"
                {...fieldErrorAriaProps(
                  'signup-password',
                  hasFieldError(field.state.meta, form.state.isSubmitted)
                )}
              />
              {(field.state.meta.isTouched || form.state.isSubmitted) &&
                field.state.meta.errors.length > 0 && (
                  <FieldError
                    inputId="signup-password"
                    message={getFieldErrorMessage(field.state.meta)}
                  />
                )}
              <PasswordStrengthMeter
                password={field.state.value ?? ''}
                config={DEFAULT_PASSWORD_CONFIG}
              />
            </div>
          )}
        </form.Field>

        {!loadingTurnstile && turnstileStatus?.enabled && (
          <form.Field name="turnstileToken">
            {(field) => (
              <div className="space-y-2">
                <Label>{m['auth.signup.security_verification']()}</Label>
                <TurnstileWidget
                  siteKey={turnstileStatus.siteKey || ''}
                  onTokenChange={(token) => field.handleChange(token || '')}
                  onError={(error) => {
                    console.error('Turnstile error:', error)
                  }}
                />
                {(field.state.meta.isTouched || form.state.isSubmitted) &&
                  field.state.meta.errors.length > 0 && (
                    <FieldError
                      inputId="signup-turnstile"
                      message={getFieldErrorMessage(field.state.meta)}
                    />
                  )}
              </div>
            )}
          </form.Field>
        )}

        <Button
          type="submit"
          data-testid="signup-submit-button"
          disabled={isSubmitting}
          className="h-11 w-full"
        >
          {isSubmitting ? m['auth.signup.submitting']() : m['auth.signup.submit']()}
        </Button>
      </form>
    </AppForm>
  )
}
