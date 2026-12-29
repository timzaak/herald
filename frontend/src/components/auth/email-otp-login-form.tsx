import { useEffect, useRef, useState } from 'react'
import { useForm } from '@tanstack/react-form'
import { z } from 'zod'
import OTPInput from 'react-otp-input'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { TurnstileWidget } from '@/components/auth/turnstile-widget'
import { AgreementLinks } from '@/components/legal/AgreementLinks'
import { Link } from '@tanstack/react-router'
import { m } from '@/paraglide/messages'
import { getFieldErrorMessage } from '@/lib/form-utils'
import { FieldError } from '@/components/shared/form-fields/field-error'
import { fieldErrorAriaProps } from '@/lib/form-utils'
import { getErrorMessage, resolveApiError } from '@/lib/error-utils'
import { toAuthConsentAgreements } from '@/data/query-options'
import {
  useEmailOtpSendMutation,
  useEmailOtpVerifyMutation,
  type EmailOtpSendConflict,
} from '@/components/auth/email-otp-mutations'
import type { LegalAgreementSummary } from '@/lib/api-generated'
import { formatDate } from '@/lib/date-utils'

const emailSchema = z.object({
  email: z.string().min(1, 'Email is required').email('Invalid email'),
})

const CODE_LENGTH = 6

interface TurnstileStatus {
  enabled: boolean
  siteKey?: string | null
}

export interface EmailOtpLoginFormProps {
  realmId: string
  clientId: string
  /** Turnstile status for `clientId`; omitted = Turnstile not configured (skipped). */
  turnstileStatus?: TurnstileStatus | null
  /**
   * The SDK applied the issued token set itself; the route owns
   * clientId rebind + navigation. No PKCE branch exists for OTP verify.
   */
  onSuccess: () => void
  /**
   * Verify answered `requires-second-factor`: the OTP alone must not complete
   * the login; the route swaps in the second-factor step keyed by the temp token.
   */
  onSecondFactorRequired?: (tempToken: string, secondFactors: string[]) => void
  onBack: () => void
  registerPath: string
}

export function EmailOtpLoginForm({
  realmId,
  clientId,
  turnstileStatus,
  onSuccess,
  onSecondFactorRequired,
  onBack,
  registerPath,
}: EmailOtpLoginFormProps) {
  const [code, setCode] = useState('')
  const [codeSent, setCodeSent] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [conflict, setConflict] = useState<EmailOtpSendConflict | null>(null)
  // Accepted agreements kept so a resend reuses them (user never re-ticks).
  const [acceptedAgreements, setAcceptedAgreements] = useState<
    Array<{ agreementType: string; versionId: string }>
  >([])
  const [turnstileToken, setTurnstileToken] = useState<string>('')

  const [countdown, setCountdown] = useState<number | null>(null)
  const countdownRef = useRef<ReturnType<typeof setInterval> | null>(null)

  const turnstileEnabled = !!turnstileStatus?.enabled
  const turnstileSiteKey = turnstileStatus?.siteKey ?? ''

  const form = useForm({
    defaultValues: { email: '' },
    onSubmit: async ({ value }) => {
      void handleSend(value.email)
    },
  })

  // Declared before the hooks that close over them (react-hooks/immutability rule).
  function clearCountdown() {
    if (countdownRef.current) {
      clearInterval(countdownRef.current)
      countdownRef.current = null
    }
    setCountdown(null)
  }

  function startCountdown(seconds: number) {
    clearCountdown()
    if (!seconds || seconds <= 0) return
    setCountdown(seconds)
    countdownRef.current = setInterval(() => {
      setCountdown((prev) => {
        if (prev === null) return null
        if (prev <= 1) {
          if (countdownRef.current) {
            clearInterval(countdownRef.current)
            countdownRef.current = null
          }
          return null
        }
        return prev - 1
      })
    }, 1000)
  }

  useEffect(() => {
    return () => clearCountdown()
  }, [])

  const sendMutation = useEmailOtpSendMutation({
    realmId,
    onSuccess: (result) => {
      if (result.conflict) {
        setConflict(result.conflict)
        clearCountdown()
        return
      }
      setConflict(null)
      setCodeSent(true)
      setCode('')
      setError(null)
      startCountdown(result.data?.expiresInSeconds ?? 0)
    },
    onError: (err) => {
      setError(getErrorMessage(err))
    },
  })

  const verifyMutation = useEmailOtpVerifyMutation({
    realmId,
    onSuccess: () => {
      clearCountdown()
      onSuccess()
    },
    onSecondFactorRequired: (tempToken, secondFactors) => {
      clearCountdown()
      onSecondFactorRequired?.(tempToken, secondFactors)
    },
    onError: (err) => {
      const status = resolveApiError(err).status
      // 429 is the only bespoke status; other failures surface the backend
      // message verbatim (distinguishes retry-able wrong-code from exhaustion).
      setError(status === 429 ? m['auth.email_otp.rate_limited']() : getErrorMessage(err))
      // Backend consumes codes one-time, so the previous code is dead after an error.
      setCode('')
    },
  })

  function handleSend(email: string, agreements?: typeof acceptedAgreements) {
    setError(null)
    setConflict(null)
    const payload = {
      email,
      clientId,
      turnstileToken: turnstileToken || undefined,
      agreements,
    }
    sendMutation.mutate(payload)
  }

  function handleVerify() {
    if (code.length !== CODE_LENGTH) return
    setError(null)
    verifyMutation.mutate({
      email: form.getFieldValue('email'),
      code,
      clientId,
      // Idempotent register-consent: required for auto-register, harmless otherwise.
      agreements: acceptedAgreements.length > 0 ? acceptedAgreements : undefined,
    })
  }

  function handleConsentAgree() {
    if (!conflict || !conflict.agreements || conflict.agreements.length === 0) return
    const agreements = toAuthConsentAgreements(conflict.agreements)
    setAcceptedAgreements(agreements)
    handleSend(form.getFieldValue('email'), agreements)
  }

  function handleConsentDecline() {
    setConflict(null)
    setError(null)
  }

  function handleResend() {
    if (countdown !== null) return
    handleSend(
      form.getFieldValue('email'),
      acceptedAgreements.length > 0 ? acceptedAgreements : undefined
    )
  }

  const isConsentRequiredConflict =
    conflict?.code === 'consent_required' && conflict.consentRequired === true
  const isNotRegisteredConflict = conflict?.code === 'email_not_registered'

  if (isConsentRequiredConflict && conflict?.agreements) {
    return (
      <div className="space-y-4" data-testid="email-otp-login-form">
        <h3 className="font-semibold">{m['auth.email_otp.consent_title']()}</h3>
        <p className="text-sm text-muted-foreground">{m['auth.email_otp.consent_description']()}</p>
        {conflict.agreements.map((agreement: LegalAgreementSummary) => (
          <div
            key={agreement.version_id}
            className="rounded border p-3"
            data-testid={`email-otp-agreement-${agreement.agreement_type}`}
          >
            <div className="font-medium">
              <AgreementLinks
                realmId={realmId}
                agreements={[agreement]}
                agreementType={agreement.agreement_type as 'terms_of_service' | 'privacy_policy'}
              />
            </div>
            <div
              className="text-sm text-muted-foreground"
              data-testid={`email-otp-agreement-${agreement.agreement_type}-version`}
            >
              {m['legal.version_label']()}: {agreement.version_no} •{' '}
              {m['legal.effective_date_label']()}: {formatDate(agreement.effective_at)}
            </div>
          </div>
        ))}
        <Button
          type="button"
          className="w-full"
          disabled={sendMutation.isPending}
          data-testid="email-otp-agree-and-continue-button"
          onClick={handleConsentAgree}
        >
          {sendMutation.isPending
            ? m['common.loading']()
            : m['auth.email_otp.agree_and_continue']()}
        </Button>
        <Button
          type="button"
          variant="outline"
          className="w-full"
          data-testid="email-otp-agreement-back-button"
          onClick={handleConsentDecline}
        >
          {m['auth.email_otp.decline_back']()}
        </Button>
      </div>
    )
  }

  if (isNotRegisteredConflict) {
    return (
      <div className="space-y-4" data-testid="email-otp-login-form">
        <div
          className="p-3 bg-warning/10 border border-warning/20 rounded text-warning text-sm"
          data-testid="email-otp-not-registered-message"
        >
          {conflict?.message ?? m['auth.email_otp.not_registered_guidance']()}
        </div>
        <Button
          type="button"
          variant="outline"
          className="w-full"
          data-testid="email-otp-back-after-conflict-button"
          onClick={() => {
            setConflict(null)
            setError(null)
          }}
        >
          {m['auth.email_otp.try_different_email']()}
        </Button>
        <div className="text-sm">
          <Link
            to={registerPath}
            className="font-medium text-primary hover:text-primary/80"
            data-testid="email-otp-register-link"
          >
            {m['auth.email_otp.register_link']()}
          </Link>
        </div>
      </div>
    )
  }

  if (codeSent) {
    const resendDisabled = countdown !== null || sendMutation.isPending || verifyMutation.isPending
    return (
      <div className="space-y-4" data-testid="email-otp-login-form">
        <div>
          <h3 className="font-semibold">{m['auth.email_otp.code_title']()}</h3>
          <p className="text-sm text-muted-foreground">
            {m['auth.email_otp.code_description']({
              email: form.getFieldValue('email'),
            })}
          </p>
        </div>

        {error && (
          <div
            className="p-3 bg-destructive/10 border border-destructive/20 rounded text-destructive text-sm"
            data-testid="email-otp-error-message"
          >
            {error}
          </div>
        )}

        <div>
          <Label htmlFor="email-otp-code-input">{m['auth.email_otp.code_label']()}</Label>
          <div className="mt-2 flex" data-testid="email-otp-code-input">
            <OTPInput
              value={code}
              onChange={setCode}
              numInputs={CODE_LENGTH}
              inputType="number"
              shouldAutoFocus
              renderInput={(props, index) => (
                <input
                  {...props}
                  key={index}
                  placeholder="•"
                  className="otp-digit-input mx-1 h-12 w-10 rounded-md border border-input bg-background text-center text-lg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                  data-testid={`email-otp-code-digit-${index}`}
                  aria-label={`${m['auth.email_otp.code_label']()} ${index + 1}`}
                />
              )}
            />
          </div>
        </div>

        <Button
          type="button"
          className="w-full"
          disabled={code.length !== CODE_LENGTH || verifyMutation.isPending}
          data-testid="email-otp-verify-btn"
          onClick={handleVerify}
        >
          {verifyMutation.isPending
            ? m['auth.email_otp.verifying']()
            : m['auth.email_otp.verify']()}
        </Button>

        <div className="flex items-center gap-2 text-sm">
          {countdown !== null ? (
            <span className="text-muted-foreground" data-testid="email-otp-resend-countdown">
              {m['auth.email_otp.resend_in']({ countdown })}
            </span>
          ) : (
            <Button
              type="button"
              variant="link"
              className="h-auto p-0"
              disabled={resendDisabled}
              data-testid="email-otp-resend-btn"
              onClick={handleResend}
            >
              {m['auth.email_otp.resend']()}
            </Button>
          )}
        </div>

        <Button
          type="button"
          variant="ghost"
          className="w-full"
          data-testid="email-otp-back-to-email-button"
          onClick={() => {
            setCodeSent(false)
            setCode('')
            setError(null)
            clearCountdown()
          }}
        >
          {m['auth.email_otp.back_to_email']()}
        </Button>
      </div>
    )
  }

  return (
    <div className="space-y-4" data-testid="email-otp-login-form">
      <div>
        <h3 className="font-semibold">{m['auth.email_otp.title']()}</h3>
        <p className="text-sm text-muted-foreground">{m['auth.email_otp.description']()}</p>
      </div>

      {error && (
        <div
          className="p-3 bg-destructive/10 border border-destructive/20 rounded text-destructive text-sm"
          data-testid="email-otp-error-message"
        >
          {error}
        </div>
      )}

      <form
        onSubmit={(e) => {
          e.preventDefault()
          form.handleSubmit()
        }}
        className="space-y-4"
      >
        <form.Field name="email" validators={{ onChange: emailSchema.shape.email }}>
          {(field) => (
            <div>
              <Label htmlFor="email-otp-email">{m['auth.email_otp.email_label']()}</Label>
              <Input
                id="email-otp-email"
                type="email"
                autoComplete="email"
                value={field.state.value}
                onBlur={field.handleBlur}
                onChange={(e) => field.handleChange(e.target.value)}
                disabled={sendMutation.isPending}
                data-testid="email-otp-email-input"
                placeholder="you@example.com"
                {...fieldErrorAriaProps('email-otp-email', field.state.meta.errors.length > 0)}
              />
              {field.state.meta.errors.length > 0 && (
                <FieldError
                  inputId="email-otp-email"
                  message={getFieldErrorMessage(field.state.meta)}
                />
              )}
            </div>
          )}
        </form.Field>

        {turnstileEnabled && turnstileSiteKey && (
          <TurnstileWidget
            siteKey={turnstileSiteKey}
            onTokenChange={(token) => setTurnstileToken(token || '')}
            onError={(err) => console.error('Turnstile error:', err)}
          />
        )}

        <Button
          type="submit"
          className="w-full"
          disabled={sendMutation.isPending}
          data-testid="email-otp-send-btn"
        >
          {sendMutation.isPending ? m['auth.email_otp.sending']() : m['auth.email_otp.send']()}
        </Button>
      </form>

      <Button
        type="button"
        variant="ghost"
        className="w-full"
        data-testid="email-otp-back-button"
        onClick={onBack}
      >
        {m['auth.email_otp.use_password_instead']()}
      </Button>
    </div>
  )
}
