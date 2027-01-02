import { SsoReauthPanel } from '@/components/auth/sso-reauth-panel'
import { strongReauthFactors } from '@/components/auth/use-reauth-factors'
import { MfaEnrollmentRequiredCard } from '@/components/auth/mfa-enrollment-required-card'
import { resolveApiError } from '@/lib/error-utils'
import { eicError } from '@/lib/eic-error-utils'
import { useState, useEffect, useRef } from 'react'
import { useMutation, useQuery } from '@tanstack/react-query'
import { deviceVerify, deviceConfirm, recordConsent } from '@/lib/api-generated'
import type { DeviceVerifyResponse, LegalAgreementSummary } from '@/lib/api-generated'
import { AuthPageWrapper } from '@/components/auth/auth-page-wrapper'
import { CodeInput } from '@/components/device/code-input'
import { AuthorizeConfirm } from '@/components/device/authorize-confirm'
import { ConsentAgreementsPanel } from '@/components/legal/ConsentAgreementsPanel'
import { getErrorMessage } from '@/lib/error-utils'
import { filterAndFormat, toBackendCode } from './device-code-utils'
import { m } from '@/paraglide/messages'
import { publicConfigQueryOptions } from '@/data/query-options'

type PageState = 'input' | 'verifying' | 'confirmed' | 'result'

interface DeviceVerificationViewProps {
  realmId: string
  initialCode?: string
}

export function DeviceVerificationView({ realmId, initialCode }: DeviceVerificationViewProps) {
  return (
    <DeviceFlow
      key={JSON.stringify([realmId, initialCode])}
      realmId={realmId}
      initialCode={initialCode}
    />
  )
}
function DeviceFlow({ realmId, initialCode }: DeviceVerificationViewProps) {
  const [challenge, setChallenge] = useState<'step' | 'enroll' | null>(null)
  const [stepUp, setStepUp] = useState(true)
  // The verified ticket, kept across the legal-consent detour: on
  // consent_required the backend only stashes it (not consumed), so the
  // post-consent resubmit must carry it again — else a second factor prompt.
  const [reauthToken, setReauthToken] = useState<string | null>(null)
  const current = useRef(false)
  useEffect(() => {
    current.current = true
    return () => {
      current.current = false
    }
  }, [])
  const { data: publicConfig } = useQuery(publicConfigQueryOptions(realmId))
  const [pageState, setPageState] = useState<PageState>(initialCode ? 'verifying' : 'input')
  const [error, setError] = useState<string | null>(null)
  const [verifyResponse, setVerifyResponse] = useState<DeviceVerifyResponse | null>(null)
  const [resultCode, setResultCode] = useState<'approved' | 'denied' | null>(null)
  const [userCode, setUserCode] = useState(initialCode ?? '')
  // Consent gate blocked an approval: device stays verified; re-confirming completes the flow.
  const [consentAgreements, setConsentAgreements] = useState<LegalAgreementSummary[] | null>(null)

  const verifyMutation = useMutation({
    mutationFn: async (code: string) => {
      const response = await deviceVerify({
        body: { user_code: code },
        path: { realmId },
      })
      if (response.error) throw response.error
      return response.data
    },
    onSuccess: (data) => {
      setError(null)
      setVerifyResponse(data)
      setPageState('confirmed')
    },
    onError: (err: unknown) => {
      setError(getErrorMessage(err))
      setPageState('input')
    },
  })

  const confirmMutation = useMutation({
    mutationFn: async ({ approved, reauthToken }: { approved: boolean; reauthToken?: string }) => {
      const response = await deviceConfirm({
        body: {
          user_code: toBackendCode(userCode),
          approved,
          ...(approved && reauthToken ? { reauthToken } : {}),
        },
        path: { realmId },
      })
      if (response.error) throw response.error
      return response.data
    },
    onSuccess: (data) => {
      setError(null)
      current.current = true
      setChallenge(null)
      if (data.consent_required && data.agreements && data.agreements.length > 0) {
        setConsentAgreements(data.agreements)
        return
      }
      setConsentAgreements(null)
      setResultCode(data.status === 'authorized' ? 'approved' : 'denied')
      setPageState('result')
    },
    onError: (err: unknown) => {
      current.current = true
      const code = resolveApiError(err).code
      // 'reauth_required' (no EIC_ prefix) is the phone-policy rejection: the
      // session's auth method may not authorize this app until a reauth
      // verifies — same surface as the EIC_MFA_* step-up.
      if (
        code === 'EIC_MFA_STEP_UP_REQUIRED' ||
        code === 'EIC_MFA_ENROLLMENT_REQUIRED' ||
        code === 'reauth_required'
      ) {
        setError(null)
        setStepUp(code === 'EIC_MFA_STEP_UP_REQUIRED')
        setChallenge(
          code === 'EIC_MFA_STEP_UP_REQUIRED' || code === 'reauth_required' ? 'step' : 'enroll'
        )
        return
      }
      setError(eicError(err))
    },
  })

  const consentMutation = useMutation({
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
      setConsentAgreements(null)
      if (current.current)
        confirmMutation.mutate({ approved: true, reauthToken: reauthToken ?? undefined })
    },
    onError: (err: unknown) => {
      setError(getErrorMessage(err))
    },
  })

  useEffect(() => {
    if (initialCode) {
      const formatted = filterAndFormat(initialCode)
      setUserCode(formatted)
      verifyMutation.mutate(toBackendCode(formatted))
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [initialCode])

  function handleCodeSubmit(code: string) {
    setError(null)
    current.current = true
    setUserCode(code)
    setPageState('verifying')
    verifyMutation.mutate(code)
  }

  function handleConfirm(approved: boolean) {
    confirmMutation.mutate({ approved })
  }

  function handleConsentDecline() {
    setConsentAgreements(null)
    setError(null)
  }

  return (
    <AuthPageWrapper whiteLabel={publicConfig?.whiteLabel} realmName={publicConfig?.realmName}>
      <div className="w-full" data-testid="device-verification-card">
        <h1
          data-testid="device-verification-title"
          className="text-xl font-semibold tracking-tight"
        >
          {m['device.title']()}
        </h1>
        <div className="mt-6">
          {error && (
            <div
              className="mb-4 p-3 bg-destructive/10 border border-destructive/20 rounded text-destructive text-sm"
              data-testid="device-verification-error"
            >
              {error}
            </div>
          )}

          {pageState === 'input' && (
            <div className="space-y-4">
              <p className="text-sm text-muted-foreground text-center">
                {m['device.enter_code_description']()}
              </p>
              <CodeInput onSubmit={handleCodeSubmit} defaultValue={initialCode} />
            </div>
          )}

          {pageState === 'verifying' && (
            <div className="py-8 text-center text-muted-foreground">
              {m['device.verifying_code']()}
            </div>
          )}

          {challenge === 'enroll' && <MfaEnrollmentRequiredCard />}
          {challenge === 'step' && (
            <SsoReauthPanel
              // MFA step-up never accepts the password factor; the
              // phone-policy reauth challenge allows the session's factors.
              allowedFactors={strongReauthFactors(undefined, stepUp)}
              isPending={confirmMutation.isPending}
              onVerified={(token) => {
                // current flips false after the ticket is consumed, so a
                // second verification can't double-submit the confirmation.
                if (current.current && challenge === 'step') {
                  current.current = false
                  setReauthToken(token)
                  confirmMutation.mutate({ approved: true, reauthToken: token })
                }
              }}
              onCancel={() => {
                current.current = false
                setChallenge(null)
                setPageState('input')
              }}
            />
          )}
          {!challenge && pageState === 'confirmed' && verifyResponse && !consentAgreements && (
            <AuthorizeConfirm
              clientAppName={verifyResponse.client_app_name}
              clientAppIconUrl={verifyResponse.client_app_icon_url}
              onConfirm={handleConfirm}
              isLoading={confirmMutation.isPending}
            />
          )}

          {pageState === 'confirmed' && consentAgreements && (
            <ConsentAgreementsPanel
              realmId={realmId}
              agreements={consentAgreements}
              isPending={consentMutation.isPending}
              title={m['device.consent_title']()}
              description={m['device.consent_description']()}
              agreeLabel={m['device.agree_and_continue']()}
              declineLabel={m['device.consent_cancel']()}
              onAgree={() => consentMutation.mutate(consentAgreements)}
              onDecline={handleConsentDecline}
              testIdPrefix="device"
            />
          )}

          {pageState === 'result' && (
            <div className="py-4 text-center" data-testid="device-verification-result">
              {resultCode === 'approved' ? (
                <div className="space-y-2">
                  <p className="text-success font-medium">
                    {m['device.authorization_successful']()}
                  </p>
                  <p className="text-sm text-muted-foreground">{m['device.return_to_device']()}</p>
                </div>
              ) : (
                <p className="text-destructive font-medium">{m['device.authorization_denied']()}</p>
              )}
            </div>
          )}
        </div>
      </div>
    </AuthPageWrapper>
  )
}
