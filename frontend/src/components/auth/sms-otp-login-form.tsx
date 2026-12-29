import { useState } from 'react'
import { useForm } from '@tanstack/react-form'
import { useMutation } from '@tanstack/react-query'
import { toast } from 'sonner'
import { z } from 'zod'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { TurnstileWidget } from '@/components/auth/turnstile-widget'
import { OtpCodeInput } from '@/components/shared'
import { useCountdown } from '@/hooks/use-countdown'
import { m } from '@/paraglide/messages'
import { getFieldErrorMessage } from '@/lib/form-utils'
import { FieldError } from '@/components/shared/form-fields/field-error'
import { fieldErrorAriaProps } from '@/lib/form-utils'
import { resolveSmsOtpError } from '@/lib/auth-utils'
import { getErrorMessage } from '@/lib/error-utils'
import { toAuthConsentAgreements } from '@/data/query-options'
import { recordConsent } from '@/lib/api-generated'
import { applyTokenSet } from '@/lib/herald-client'
import {
  useSmsOtpSendMutation,
  useSmsOtpVerifyMutation,
  type SmsOtpVerifyOAuthParams,
} from '@/components/auth/sms-otp-mutations'
import type { AuthConsentAgreement, LegalAgreementSummary } from '@/lib/api-generated'
import type { BrowserTokenResponse } from 'herald-auth-web'
import { ConsentAgreementsPanel } from '@/components/legal/ConsentAgreementsPanel'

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
  /** Downstream OAuth context (third-party authorize flow); absent = first-party PKCE login. */
  oauthParams?: SmsOtpVerifyOAuthParams | null
  /**
   * The token family is established (SDK-applied or first-party PKCE-exchanged);
   * the route owns binding + hydration + navigation.
   */
  onSuccess: () => void
  /**
   * Verify answered `requires-second-factor`: the OTP alone must not complete
   * the login; the route swaps in the second-factor step keyed by the temp token.
   */
  onSecondFactorRequired?: (tempToken: string, secondFactors: string[]) => void
  /**
   * Verify answered `oauth-redirect`: the route performs the top-level
   * navigation; the form never touches `window.location`.
   */
  onOAuthRedirect?: (redirectTo: string) => void
  onBack: () => void
}

export function SmsOtpLoginForm({
  realmId,
  clientId,
  turnstileStatus,
  oauthParams,
  onSuccess,
  onSecondFactorRequired,
  onOAuthRedirect,
  onBack,
}: SmsOtpLoginFormProps) {
  const [code, setCode] = useState('')
  const [codeSent, setCodeSent] = useState(false)
  // Backend-derived masked number; the frontend never computes or stores the raw number.
  const [maskedPhone, setMaskedPhone] = useState<string | null>(null)
  const [error, setError] = useState<string | null>(null)
  // Legal-consent gate: the code was right but the login needs agreements.
  const [consentGate, setConsentGate] = useState<{
    agreements: LegalAgreementSummary[]
    restrictedSession: BrowserTokenResponse | null
  } | null>(null)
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
      // Uniform anti-enumeration feedback: registered and unregistered
      // numbers both land here — advance to the code step; never branch on
      // registration state.
      setCodeSent(true)
      setCode('')
      setError(null)
      setMaskedPhone(result.maskedPhone)
      setTurnstileToken('')
      setSendAttempt((n) => n + 1)
      startCountdown(result.expiresInSeconds)
    },
    onError: (err) => {
      // The failed send still consumed this step's Turnstile token (siteverify
      // runs before any business check): remount a fresh widget.
      setError(resolveSmsOtpError(err, 'send'))
      setTurnstileToken('')
      setSendAttempt((n) => n + 1)
    },
  })

  // Records the consent through the gate's restricted session; on success the
  // user re-sends a fresh code — the next verify passes the satisfied gate.
  const consentRecord = useMutation({
    mutationFn: async (agreements: LegalAgreementSummary[]) => {
      const response = await recordConsent({
        body: {
          agreements: agreements.map((a) => ({
            agreement_type: a.agreement_type,
            version_id: a.version_id,
          })),
        },
      })
      if (response.error) throw response.error
    },
    onSuccess: () => {
      setConsentGate(null)
      setError(null)
      // Back to the code step with a spent code cleared: the user re-sends and
      // verifies to mint the full session (the restricted family stays bound
      // until the successful verify replaces it).
      setCode('')
      toast.success(m['auth.login.reconsent_recorded']())
    },
    onError: (err: unknown) => {
      setError(getErrorMessage(err))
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
    onConsentRequired: (agreements: LegalAgreementSummary[], restrictedSession) => {
      clearCountdown()
      setTurnstileToken('')
      setConsentGate({ agreements, restrictedSession })
    },
    onOAuthRedirect: (redirectTo) => onOAuthRedirect?.(redirectTo),
    onError: (err) => {
      setError(resolveSmsOtpError(err, 'verify'))
      setConsentGate(null)
      // Backend consumes codes one-time and verifies the token before reading
      // the code: clear both so a retry re-enters the code and gets a fresh token.
      setCode('')
      setTurnstileToken('')
      setSendAttempt((n) => n + 1)
    },
  })

  function handleSend(phone: string) {
    setError(null)
    setConsentGate(null)
    sendMutation.mutate({
      phone: phone.trim(),
      clientId,
      turnstileToken: turnstileToken || undefined,
    })
  }

  function handleVerify(agreements?: AuthConsentAgreement[]) {
    if (code.length !== CODE_LENGTH) return
    setError(null)
    verifyMutation.mutate({
      phone: form.getFieldValue('phone').trim(),
      code,
      clientId,
      turnstileToken: turnstileToken || undefined,
      agreements,
      oauthParams,
    })
  }

  function handleResend() {
    if (countdown !== null) return
    handleSend(form.getFieldValue('phone'))
  }

  function handleConsentAgree() {
    if (!consentGate) return
    // Preferred path (backend minted the gate's restricted session): record
    // the consent through it — the one-time code this session's verify
    // consumed is spent, so re-verifying with agreements can only 400.
    if (consentGate.restrictedSession) {
      applyTokenSet({
        realmId,
        accessToken: consentGate.restrictedSession.accessToken,
        refreshToken: consentGate.restrictedSession.refreshToken,
        clientId,
      })
      consentRecord.mutate(consentGate.agreements)
      return
    }
    // Older backend without the scoped family: fall back to re-submitting the
    // verify with the agreements attached (best effort).
    const agreements = toAuthConsentAgreements(consentGate.agreements)
    setConsentGate(null)
    handleVerify(agreements)
  }

  function handleConsentDecline() {
    setConsentGate(null)
    setError(null)
  }

  if (consentGate) {
    return (
      <div className="space-y-4" data-testid="phone-otp-login-form">
        <ConsentAgreementsPanel
          realmId={realmId}
          agreements={consentGate.agreements}
          isPending={consentRecord.isPending || verifyMutation.isPending}
          title={m['auth.login.reconsent_title']()}
          description={m['auth.login.reconsent_description']()}
          agreeLabel={m['auth.login.agree_and_continue']()}
          declineLabel={m['auth.email_otp.decline_back']()}
          onAgree={handleConsentAgree}
          onDecline={handleConsentDecline}
          testIdPrefix="phone-otp"
        />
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
          {/* Neutral anti-enumeration hint: shown for every send outcome — it
          must not differ between registered and unregistered numbers. */}
          <p className="mt-1 text-sm text-muted-foreground" data-testid="phone-otp-neutral-hint">
            {m['auth.phone_otp.neutral_hint']()}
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
          onClick={() => handleVerify()}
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
                {...fieldErrorAriaProps('phone-otp-phone', field.state.meta.errors.length > 0)}
              />
              {field.state.meta.errors.length > 0 && (
                <FieldError
                  inputId="phone-otp-phone"
                  message={getFieldErrorMessage(field.state.meta)}
                />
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
