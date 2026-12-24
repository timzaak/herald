import { useEffect, useRef, useState } from 'react'
import { Button } from '@/components/ui/button'
import { KeyRound } from 'lucide-react'
import { m } from '@/paraglide/messages'
import { withTimeout } from '@/lib/totp-utils'
import { isConsentRequired } from '@/lib/auth-utils'
import { isWebAuthnSupported, prepareRequestOptions, serializeAssertion } from '@/lib/passkey-utils'
import type { AssertionResultJSON } from 'herald-auth-web'
import { mapLoginResultToResponse } from '@/lib/auth-service'
import { ensureHeraldClient } from '@/lib/herald-client'
import type {
  PasskeyVerifyResponse,
  PasskeyOAuthRequest,
  LegalAgreementSummary,
} from '@/lib/api-generated'
import { AgreementLinks } from '@/components/legal/AgreementLinks'
import { toAuthConsentAgreements } from '@/data/query-options'
import { formatDate } from '@/lib/date-utils'

export interface PasskeyLoginFormProps {
  realmId: string
  clientId: string
  turnstileToken?: string
  /** Forwarded OAuth context (complete triple) when present in the login URL. */
  oauth?: PasskeyOAuthRequest | null
  /**
   * The consent interlock is re-checked internally; fires only for a
   * fully-completed login (re-consent UI shown inline otherwise).
   */
  onSuccess: (response: PasskeyVerifyResponse) => void
  /** Mount-time signal that passkey is unavailable (options 404 / no WebAuthn); failures are silent. */
  onUnavailable?: () => void
}

/**
 * WebAuthn conditional UI: on mount the begin challenge is fetched once and the
 * conditional (autofill) request stays pending; the explicit button re-arms the
 * same challenge with mediation 'optional'. If consent is required, the last
 * assertion is replayed with the accepted agreements. All failures collapse to
 * the single unified message — backend detail is never surfaced.
 */
export function PasskeyLoginForm({
  realmId,
  clientId,
  turnstileToken,
  oauth,
  onSuccess,
  onUnavailable,
}: PasskeyLoginFormProps) {
  const webAuthnSupported = isWebAuthnSupported()
  const [error, setError] = useState<string | null>(null)
  const [verifying, setVerifying] = useState(false)
  const [pendingConsent, setPendingConsent] = useState<LegalAgreementSummary[] | null>(null)
  // Reactive mirror of optionsRef: refs alone don't re-render, so the button would stay disabled forever.
  const [optionsReady, setOptionsReady] = useState(false)

  // Begin-challenge held in refs so conditional UI and the explicit button share the same authToken/options.
  const authTokenRef = useRef<string | null>(null)
  const optionsRef = useRef<unknown>(null)
  // Last assertion kept for the re-consent replay (assertion is single-use, but the
  // backend re-issues the challenge tied to the same authToken).
  const lastAssertionRef = useRef<unknown>(null)
  const mountedRef = useRef(true)

  useEffect(() => {
    mountedRef.current = true
    return () => {
      mountedRef.current = false
    }
  }, [])

  // Cancelled on unmount so a late credential selection after navigation does nothing.
  const abortRef = useRef<AbortController | null>(null)

  async function postVerify(
    assertion: unknown,
    agreements?: ReturnType<typeof toAuthConsentAgreements>
  ): Promise<PasskeyVerifyResponse | null> {
    const authToken = authTokenRef.current
    if (!authToken) return null

    const result = await withTimeout(
      ensureHeraldClient(realmId).passkey.loginFinish({
        authToken,
        assertion: assertion as AssertionResultJSON,
        ...(agreements ? { agreements } : {}),
      })
    )

    if (!mountedRef.current) return null
    // The SDK applies the token set itself on the success branch; map the
    // multi-branch result back to the legacy shape the route consumes.
    return mapLoginResultToResponse(result) as unknown as PasskeyVerifyResponse
  }

  async function runVerify(credential: PublicKeyCredential): Promise<void> {
    const assertion = serializeAssertion(credential)
    lastAssertionRef.current = assertion

    setError(null)
    setVerifying(true)
    try {
      const data = await postVerify(assertion)
      if (!data) return

      if (isConsentRequired(data)) {
        setPendingConsent(data.agreements ?? [])
        return
      }
      setPendingConsent(null)
      onSuccess(data)
    } catch {
      if (mountedRef.current) {
        setError(m['auth.login.passkey_verification_failed']())
      }
    } finally {
      if (mountedRef.current) setVerifying(false)
    }
  }

  async function armConditional(): Promise<void> {
    const options = optionsRef.current
    if (!options) return

    const controller = new AbortController()
    abortRef.current?.abort()
    abortRef.current = controller

    try {
      const credential = await navigator.credentials.get({
        ...prepareRequestOptions(options, 'conditional'),
        signal: controller.signal,
      })
      if (!credential) return
      await runVerify(credential as PublicKeyCredential)
    } catch {
      // Conditional UI is best-effort: abort (unmount / button) or autofill dismissal must NOT show an error.
    }
  }

  async function beginAndArm(signal: AbortSignal): Promise<void> {
    try {
      const herald = ensureHeraldClient(realmId)
      // The parent resolved the product client (console vs account center) — rebind the SDK's request-body clientId.
      herald.tokens.bindClientId(clientId)
      const data = await withTimeout(
        herald.passkey.loginBegin({
          ...(turnstileToken ? { turnstileToken } : {}),
          ...(oauth ? { oauth } : {}),
        })
      )

      if (!mountedRef.current || signal.aborted) return

      authTokenRef.current = data.authToken
      optionsRef.current = data.options
      if (mountedRef.current) setOptionsReady(true)

      await armConditional()
    } catch {
      if (mountedRef.current) onUnavailable?.()
    }
  }

  useEffect(() => {
    if (!webAuthnSupported) {
      onUnavailable?.()
      return
    }

    const controller = new AbortController()
    void beginAndArm(controller.signal)
    return () => {
      controller.abort()
      abortRef.current?.abort()
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [realmId, clientId])

  async function handleUsePasskey(): Promise<void> {
    const options = optionsRef.current
    if (!options || verifying) return

    abortRef.current?.abort()
    setError(null)
    const controller = new AbortController()
    abortRef.current = controller

    try {
      const credential = await navigator.credentials.get({
        ...prepareRequestOptions(options, 'optional'),
        signal: controller.signal,
      })
      if (!credential) return
      await runVerify(credential as PublicKeyCredential)
    } catch {
      // Dismissal / abort is silent; genuine verify failures surface inside runVerify.
    }
  }

  async function handleConsentAgree(): Promise<void> {
    if (!pendingConsent || !lastAssertionRef.current) return
    setError(null)
    setVerifying(true)
    try {
      const data = await postVerify(
        lastAssertionRef.current,
        toAuthConsentAgreements(pendingConsent)
      )
      if (!data) return
      setPendingConsent(null)
      onSuccess(data)
    } catch {
      if (mountedRef.current) {
        setError(m['auth.login.passkey_verification_failed']())
      }
    } finally {
      if (mountedRef.current) setVerifying(false)
    }
  }

  if (!webAuthnSupported) {
    return (
      <p className="text-sm text-muted-foreground" data-testid="passkey-unsupported-message">
        {m['auth.login.passkey_unsupported']()}
      </p>
    )
  }

  if (pendingConsent) {
    return (
      <div className="space-y-4" data-testid="passkey-login-form">
        <h3 className="font-semibold">{m['auth.login.reconsent_title']()}</h3>
        <p className="text-sm text-muted-foreground">{m['auth.login.reconsent_description']()}</p>
        {pendingConsent.map((agreement) => (
          <div
            key={agreement.version_id}
            className="rounded border p-3"
            data-testid={`passkey-reconsent-agreement-${agreement.agreement_type}`}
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
              data-testid={`passkey-reconsent-agreement-${agreement.agreement_type}-version`}
            >
              {m['legal.version_label']()}: {agreement.version_no} •{' '}
              {m['legal.effective_date_label']()}: {formatDate(agreement.effective_at)}
            </div>
          </div>
        ))}
        <Button
          type="button"
          className="w-full"
          disabled={verifying}
          data-testid="passkey-agree-and-continue-button"
          onClick={handleConsentAgree}
        >
          {verifying ? m['common.loading']() : m['auth.login.agree_and_continue']()}
        </Button>
      </div>
    )
  }

  return (
    <div className="space-y-2" data-testid="passkey-login-form">
      <Button
        type="button"
        variant="outline"
        className="w-full"
        onClick={handleUsePasskey}
        disabled={verifying || !optionsReady}
        data-testid="passkey-login-button"
      >
        <KeyRound className="mr-2 h-4 w-4" />
        {m['auth.login.passkey_use_button']()}
      </Button>

      {error && (
        <p className="text-sm text-destructive" data-testid="passkey-verification-error">
          {error}
        </p>
      )}
    </div>
  )
}
