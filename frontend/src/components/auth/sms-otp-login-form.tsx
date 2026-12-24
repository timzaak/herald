import { useState } from 'react'
import { useForm } from '@tanstack/react-form'
import { z } from 'zod'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { TurnstileWidget } from '@/components/auth/turnstile-widget'
import { OtpCodeInput } from '@/components/shared'
import { useCountdown } from '@/hooks/use-countdown'
import { Link } from '@tanstack/react-router'
import { m } from '@/paraglide/messages'
import { getFieldErrorMessage } from '@/lib/form-utils'
import { getErrorMessage, resolveApiError } from '@/lib/error-utils'
import {
  useSmsOtpSendMutation,
  useSmsOtpVerifyMutation,
  type SmsOtpSendConflict,
} from '@/components/auth/sms-otp-mutations'

// Non-empty only: the server is the phone format authority (DEC-phone-login-004).
const phoneSchema = z.string().min(1, 'Phone number is required')

const CODE_LENGTH = 6

interface TurnstileStatus {
  enabled: boolean
  siteKey?: string | null
}

export interface SmsOtpLoginFormProps {
  realmId: string
  clientId: string
  /** Turnstile status for `clientId`; omitted = Turnstile not configured (skipped). */
  turnstileStatus?: TurnstileStatus | null
  /**
   * The SDK applied the issued token set itself; the route owns token-family
   * binding + navigation.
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

export function SmsOtpLoginForm({
  realmId,
  clientId,
  turnstileStatus,
  onSuccess,
  onSecondFactorRequired,
  onBack,
  registerPath,
}: SmsOtpLoginFormProps) {
  const [code, setCode] = useState('')
  const [codeSent, setCodeSent] = useState(false)
  // Backend-derived masked number; the frontend never computes or stores the raw number.
  const [maskedPhone, setMaskedPhone] = useState<string | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [conflict, setConflict] = useState<SmsOtpSendConflict | null>(null)
  const [turnstileToken, setTurnstileToken] = useState<string>('')
  // Turnstile tokens are single-use with no widget reset channel: every attempt
  // that consumes a token bumps this counter to remount a fresh widget.
  const [sendAttempt, setSendAttempt] = useState(0)

  const { countdown, startCountdown, clearCountdown } = useCountdown()

  const turnstileEnabled = !!turnstileStatus?.enabled
  const turnstileSiteKey = turnstileStatus?.siteKey ?? ''

  const form = useForm({
    defaultValues: { phone: '' },
    onSubmit: async ({ value }) => {
      void handleSend(value.phone)
    },
  })

  const sendMutation = useSmsOtpSendMutation({
    realmId,
    onSuccess: (result) => {
      if (result.conflict) {
        setConflict(result.conflict)
        // Branching into the conflict UI: drop the countdown and consumed token.
        clearCountdown()
        setTurnstileToken('')
        return
      }
      setConflict(null)
      setCodeSent(true)
      setCode('')
      setError(null)
      setMaskedPhone(result.data?.maskedPhone ?? null)
      setTurnstileToken('')
      setSendAttempt((n) => n + 1)
      startCountdown(result.data?.expiresInSeconds ?? 0)
    },
    onError: (err) => {
      // 502 (channel/upstream failure) gets a bespoke message; all other errors
      // surface the backend message verbatim. The failed request still consumed
      // this step's Turnstile token (siteverify runs before any business check).
      const status = resolveApiError(err).status
      setError(status === 502 ? m['auth.phone_otp.send_failed']() : getErrorMessage(err))
      setTurnstileToken('')
      setSendAttempt((n) => n + 1)
    },
  })

  const verifyMutation = useSmsOtpVerifyMutation({
    realmId,
    onSuccess: () => {
      clearCountdown()
      onSuccess()
    },
    onSecondFactorRequired: (tempToken, secondFactors) => {
      clearCountdown()
      onSecondFactorRequired?.(tempToken, secondFactors)
    },
    onConflict: (result) => {
      clearCountdown()
      setTurnstileToken('')
      setConflict(result)
    },
    onError: (err) => {
      const status = resolveApiError(err).status
      // 429 is the only bespoke status; other failures surface the backend
      // message verbatim (distinguishes retry-able wrong-code from exhaustion).
      setError(status === 429 ? m['auth.phone_otp.rate_limited']() : getErrorMessage(err))
      // Backend consumes codes one-time and verifies the token before reading
      // the code: clear both so a retry re-enters the code and gets a fresh token.
      setCode('')
      setTurnstileToken('')
      setSendAttempt((n) => n + 1)
    },
  })

  function handleSend(phone: string) {
    setError(null)
    setConflict(null)
    sendMutation.mutate({
      phone: phone.trim(),
      clientId,
      turnstileToken: turnstileToken || undefined,
    })
  }

  function handleVerify() {
    if (code.length !== CODE_LENGTH) return
    setError(null)
    verifyMutation.mutate({
      phone: form.getFieldValue('phone').trim(),
      code,
      clientId,
      turnstileToken: turnstileToken || undefined,
    })
  }

  function handleResend() {
    if (countdown !== null) return
    handleSend(form.getFieldValue('phone'))
  }

  const isNotRegisteredConflict = conflict?.code === 'phone_not_registered'

  if (isNotRegisteredConflict) {
    return (
      <div className="space-y-4" data-testid="phone-otp-login-form">
        <div
          className="p-3 bg-warning/10 border border-warning/20 rounded text-warning text-sm"
          data-testid="phone-otp-not-registered-message"
        >
          {conflict?.message ?? m['auth.phone_otp.not_registered_guidance']()}
        </div>
        <Button
          type="button"
          variant="outline"
          className="w-full"
          data-testid="phone-otp-back-after-conflict-button"
          onClick={() => {
            // Full reset to the phone step — landing on the old number's code step would loop failing verifies.
            setConflict(null)
            setError(null)
            setCodeSent(false)
            setCode('')
            setMaskedPhone(null)
            setTurnstileToken('')
            clearCountdown()
          }}
        >
          {m['auth.phone_otp.try_different_phone']()}
        </Button>
        <div className="text-sm">
          <Link
            to={registerPath}
            className="font-medium text-primary hover:text-primary/80"
            data-testid="phone-otp-register-link"
          >
            {m['auth.phone_otp.register_link']()}
          </Link>
        </div>
      </div>
    )
  }

  if (codeSent) {
    const resendDisabled = countdown !== null || sendMutation.isPending || verifyMutation.isPending
    return (
      <div className="space-y-4" data-testid="phone-otp-login-form">
        <div>
          <h3 className="font-semibold">{m['auth.phone_otp.code_title']()}</h3>
          <p className="text-sm text-muted-foreground">
            {m['auth.phone_otp.code_description']({
              maskedPhone: maskedPhone ?? '',
            })}
          </p>
        </div>

        {error && (
          <div
            className="p-3 bg-destructive/10 border border-destructive/20 rounded text-destructive text-sm"
            data-testid="phone-otp-error-message"
          >
            {error}
          </div>
        )}

        {/* Fresh widget per attempt: a solved widget never issues another single-use token. */}
        {turnstileEnabled && turnstileSiteKey && (
          <TurnstileWidget
            key={sendAttempt}
            siteKey={turnstileSiteKey}
            onTokenChange={(token) => setTurnstileToken(token || '')}
            onError={(err) => console.error('Turnstile error:', err)}
          />
        )}

        <div>
          <Label htmlFor="phone-otp-code-input">{m['auth.phone_otp.code_label']()}</Label>
          <OtpCodeInput
            value={code}
            onChange={setCode}
            numInputs={CODE_LENGTH}
            testIdBase="phone-otp-code"
            ariaLabel={m['auth.phone_otp.code_label']()}
          />
        </div>

        <Button
          type="button"
          className="w-full"
          disabled={code.length !== CODE_LENGTH || verifyMutation.isPending}
          data-testid="phone-otp-verify-btn"
          onClick={handleVerify}
        >
          {verifyMutation.isPending
            ? m['auth.phone_otp.verifying']()
            : m['auth.phone_otp.verify']()}
        </Button>

        <div className="flex items-center gap-2 text-sm">
          {countdown !== null ? (
            <span className="text-muted-foreground" data-testid="phone-otp-resend-countdown">
              {m['auth.phone_otp.resend_in']({ countdown })}
            </span>
          ) : (
            <Button
              type="button"
              variant="link"
              className="h-auto p-0"
              disabled={resendDisabled}
              data-testid="phone-otp-resend-btn"
              onClick={handleResend}
            >
              {m['auth.phone_otp.resend']()}
            </Button>
          )}
        </div>

        <Button
          type="button"
          variant="ghost"
          className="w-full"
          data-testid="phone-otp-back-to-phone-button"
          onClick={() => {
            setCodeSent(false)
            setCode('')
            setError(null)
            setMaskedPhone(null)
            // A stale token must never ride the next send.
            setTurnstileToken('')
            clearCountdown()
          }}
        >
          {m['auth.phone_otp.back_to_phone']()}
        </Button>
      </div>
    )
  }

  return (
    <div className="space-y-4" data-testid="phone-otp-login-form">
      <div>
        <h3 className="font-semibold">{m['auth.phone_otp.title']()}</h3>
        <p className="text-sm text-muted-foreground">{m['auth.phone_otp.description']()}</p>
      </div>

      {error && (
        <div
          className="p-3 bg-destructive/10 border border-destructive/20 rounded text-destructive text-sm"
          data-testid="phone-otp-error-message"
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
        <form.Field name="phone" validators={{ onChange: phoneSchema }}>
          {(field) => (
            <div>
              <Label htmlFor="phone-otp-phone">{m['auth.phone_otp.phone_label']()}</Label>
              <Input
                id="phone-otp-phone"
                type="tel"
                autoComplete="tel"
                value={field.state.value}
                onBlur={field.handleBlur}
                onChange={(e) => field.handleChange(e.target.value)}
                disabled={sendMutation.isPending}
                data-testid="phone-otp-phone-input"
                placeholder="+86 138 0013 8000"
              />
              {field.state.meta.errors.length > 0 && (
                <p className="text-sm text-destructive mt-1">
                  {getFieldErrorMessage(field.state.meta)}
                </p>
              )}
            </div>
          )}
        </form.Field>

        {turnstileEnabled && turnstileSiteKey && (
          <TurnstileWidget
            key={sendAttempt}
            siteKey={turnstileSiteKey}
            onTokenChange={(token) => setTurnstileToken(token || '')}
            onError={(err) => console.error('Turnstile error:', err)}
          />
        )}

        <Button
          type="submit"
          className="w-full"
          disabled={sendMutation.isPending}
          data-testid="phone-otp-send-btn"
        >
          {sendMutation.isPending ? m['auth.phone_otp.sending']() : m['auth.phone_otp.send']()}
        </Button>
      </form>

      <Button
        type="button"
        variant="ghost"
        className="w-full"
        data-testid="phone-otp-back-button"
        onClick={onBack}
      >
        {m['auth.phone_otp.use_password_instead']()}
      </Button>
    </div>
  )
}
