// SMS-OTP send/verify mutations. Send resolves the uniform 200 for registered
// and unregistered numbers alike (anti-enumeration — no 409 branch); every
// non-2xx rejects as a `HeraldError`.

import { useMutation } from '@tanstack/react-query'
import { toast } from 'sonner'
import type { BrowserTokenResponse } from 'herald-auth-web'
import type {
  AuthConsentAgreement,
  LegalAgreementSummary,
  SmsOtpSendResponse,
} from '@/lib/api-generated'
import { ensureHeraldClient } from '@/lib/herald-client'
import { beginFirstPartyPkceFlow, tryCompletePkceExchange } from '@/lib/auth-utils'
import { conflictAgreements } from '@/components/auth/email-otp-mutations'
import { m } from '@/paraglide/messages'

export interface UseSmsOtpSendMutationOptions {
  realmId: string
  onSuccess?: (result: SmsOtpSendResponse) => void
  onError?: (error: unknown) => void
}

export function useSmsOtpSendMutation({
  realmId,
  onSuccess,
  onError,
}: UseSmsOtpSendMutationOptions) {
  return useMutation({
    mutationFn: async (payload: {
      phone: string
      clientId: string
      turnstileToken?: string | null
    }): Promise<SmsOtpSendResponse> => {
      const herald = ensureHeraldClient(realmId)
      herald.tokens.bindClientId(payload.clientId)
      // The SMS template language rides the client-level `locale` getter
      // (Accept-Language) injected by the SDK transport.
      const result = await herald.loginWithSmsOtp.send({
        phone: payload.phone,
        ...(payload.turnstileToken ? { turnstileToken: payload.turnstileToken } : {}),
      })
      return {
        message: result.message,
        expiresInSeconds: result.expiresInSeconds,
        maskedPhone: result.maskedPhone,
      }
    },
    onSuccess: (result) => {
      toast.success(m['auth.phone_otp.send_success']())
      onSuccess?.(result)
    },
    onError: (error) => {
      onError?.(error)
    },
  })
}

export interface SmsOtpVerifyOAuthParams {
  oauthClientId: string
  redirectUri: string
  state: string
}

export interface UseSmsOtpVerifyMutationOptions {
  realmId: string
  onSuccess?: () => void
  /** Verify answered `requires-second-factor`: no tokens issued; caller routes to the second-factor step. */
  onSecondFactorRequired?: (tempToken: string, secondFactors: string[]) => void
  /** Verify answered `consent-required`: caller renders the agreements; the gate's restricted session (when present) records them — the one-time code is already spent. */
  onConsentRequired?: (
    agreements: LegalAgreementSummary[],
    restrictedSession: BrowserTokenResponse | null
  ) => void
  /** Verify answered `oauth-redirect` for a third-party downstream: the route performs the top-level navigation. */
  onOAuthRedirect?: (redirectTo: string) => void
  onError?: (error: unknown) => void
}

/**
 * Carried as data, not resolved as plain success: TanStack fires hook-level
 * `onSuccess` for every resolved mutationFn, so second-factor routing and login
 * completion stay mutually exclusive.
 */
type SmsOtpVerifyOutcome =
  | { kind: 'success' }
  | { kind: 'second-factor'; tempToken: string; secondFactors: string[] }
  | {
      kind: 'consent'
      agreements: LegalAgreementSummary[]
      restrictedSession: BrowserTokenResponse | null
    }
  | { kind: 'oauth-redirect'; redirectTo: string }

export function useSmsOtpVerifyMutation({
  realmId,
  onSuccess,
  onSecondFactorRequired,
  onConsentRequired,
  onOAuthRedirect,
  onError,
}: UseSmsOtpVerifyMutationOptions) {
  return useMutation({
    mutationFn: async (payload: {
      phone: string
      code: string
      clientId: string
      turnstileToken?: string | null
      agreements?: AuthConsentAgreement[]
      oauthParams?: SmsOtpVerifyOAuthParams | null
    }): Promise<SmsOtpVerifyOutcome> => {
      const herald = ensureHeraldClient(realmId)
      herald.tokens.bindClientId(payload.clientId)
      // First-party (no downstream OAuth context): bootstrap the shared PKCE
      // flow so verify issues a FirstParty session through the OAuth token
      // exchange instead of a direct-signed CustomUserUi family.
      const pkceParams =
        payload.oauthParams ?? (await beginFirstPartyPkceFlow(realmId, payload.clientId))
      const result = await herald.loginWithSmsOtp.verify({
        phone: payload.phone,
        code: payload.code,
        // Backend enforces Turnstile on verify too — send already consumed the phone-step token.
        ...(payload.turnstileToken ? { turnstileToken: payload.turnstileToken } : {}),
        ...(payload.agreements ? { agreements: payload.agreements } : {}),
        ...(pkceParams ?? {}),
      })
      if (result.kind === 'requires-second-factor' && result.tempToken) {
        return {
          kind: 'second-factor',
          tempToken: result.tempToken,
          secondFactors: result.secondFactors,
        }
      }
      if (result.kind === 'consent-required') {
        return {
          kind: 'consent',
          // Raw DEC-js-sdk-013 passthrough: the backend summary carries the
          // display fields the consent panel renders.
          agreements: conflictAgreements(result.agreements),
          restrictedSession: result.restrictedSession ?? null,
        }
      }
      if (result.kind === 'oauth-redirect') {
        // First-party callback: exchange locally (throws on failure); any other
        // redirect belongs to a third-party downstream (the SDK never exchanges,
        // DEC-js-sdk-008) and goes back to the route for top-level navigation.
        const exchanged = await tryCompletePkceExchange(realmId, result.redirectTo)
        if (!exchanged) {
          return { kind: 'oauth-redirect', redirectTo: result.redirectTo }
        }
        return { kind: 'success' }
      }
      if (result.kind !== 'success') {
        throw new Error(`Unexpected sms-OTP verify result: ${result.kind}`)
      }
      return { kind: 'success' }
    },
    onSuccess: (outcome) => {
      if (outcome.kind === 'second-factor') {
        onSecondFactorRequired?.(outcome.tempToken, outcome.secondFactors)
        return
      }
      if (outcome.kind === 'consent') {
        onConsentRequired?.(outcome.agreements, outcome.restrictedSession)
        return
      }
      if (outcome.kind === 'oauth-redirect') {
        onOAuthRedirect?.(outcome.redirectTo)
        return
      }
      onSuccess?.()
    },
    onError: (error) => {
      onError?.(error)
    },
  })
}
