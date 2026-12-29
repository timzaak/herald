// Email-OTP send/verify mutations. Send's two 409 outcomes (consent_required /
// email_not_registered) arrive as the SDK `conflict` branch, surfaced as data.

import { useMutation } from '@tanstack/react-query'
import { toast } from 'sonner'
import type { ConsentAgreement } from 'herald-auth-web'
import type { EmailOtpSendResponse, LegalAgreementSummary } from '@/lib/api-generated'
import { ensureHeraldClient } from '@/lib/herald-client'
import { m } from '@/paraglide/messages'

export interface EmailOtpSendConflict {
  code: string
  consentRequired?: boolean | null
  agreements?: LegalAgreementSummary[] | null
  message: string
}

export interface EmailOtpSendResult {
  data: EmailOtpSendResponse | null
  conflict: EmailOtpSendConflict | null
}

/** Restore the raw snake_case summaries the consent UI renders (DEC-js-sdk-013 raw passthrough). */
export function conflictAgreements(agreements: ConsentAgreement[]): LegalAgreementSummary[] {
  return agreements.map(
    (a) =>
      (a.raw ?? {
        agreement_type: a.agreementType,
        version_id: a.versionId,
      }) as LegalAgreementSummary
  )
}

export interface UseEmailOtpSendMutationOptions {
  realmId: string
  onSuccess?: (result: EmailOtpSendResult) => void
  onError?: (error: unknown) => void
}

/** 409 is returned as data (conflict set), not thrown, so the form branches without try/catch. */
export function useEmailOtpSendMutation({
  realmId,
  onSuccess,
  onError,
}: UseEmailOtpSendMutationOptions) {
  return useMutation({
    mutationFn: async (payload: {
      email: string
      clientId: string
      turnstileToken?: string | null
      agreements?: Array<{ agreementType: string; versionId: string }>
    }): Promise<EmailOtpSendResult> => {
      const herald = ensureHeraldClient(realmId)
      herald.tokens.bindClientId(payload.clientId)
      const result = await herald.loginWithEmailOtp.send({
        email: payload.email,
        ...(payload.turnstileToken ? { turnstileToken: payload.turnstileToken } : {}),
        ...(payload.agreements ? { agreements: payload.agreements } : {}),
      })
      if (result.kind === 'conflict') {
        return {
          data: null,
          conflict: {
            code: result.code,
            consentRequired: result.consentRequired,
            agreements: result.agreements.length > 0 ? conflictAgreements(result.agreements) : null,
            message: result.message,
          },
        }
      }
      return {
        data: {
          message: result.message,
          expiresInSeconds: result.expiresInSeconds,
        } as EmailOtpSendResponse,
        conflict: null,
      }
    },
    onSuccess: (result) => {
      if (result.data) {
        toast.success(m['auth.email_otp.send_success']())
      }
      onSuccess?.(result)
    },
    onError: (error) => {
      onError?.(error)
    },
  })
}

export interface UseEmailOtpVerifyMutationOptions {
  realmId: string
  onSuccess?: () => void
  /** Verify answered `requires-second-factor`: no tokens issued; caller routes to the second-factor step. */
  onSecondFactorRequired?: (tempToken: string, secondFactors: string[]) => void
  onError?: (error: unknown) => void
}

type EmailOtpVerifyOutcome =
  | { kind: 'success' }
  | { kind: 'second-factor'; tempToken: string; secondFactors: string[] }

/** On success the SDK applies the token set itself; onSuccess carries no payload (no PKCE branch). */
export function useEmailOtpVerifyMutation({
  realmId,
  onSuccess,
  onSecondFactorRequired,
  onError,
}: UseEmailOtpVerifyMutationOptions) {
  return useMutation({
    mutationFn: async (payload: {
      email: string
      code: string
      clientId: string
      agreements?: Array<{ agreementType: string; versionId: string }>
    }): Promise<EmailOtpVerifyOutcome> => {
      const herald = ensureHeraldClient(realmId)
      herald.tokens.bindClientId(payload.clientId)
      const result = await herald.loginWithEmailOtp.verify({
        email: payload.email,
        code: payload.code,
        ...(payload.agreements ? { agreements: payload.agreements } : {}),
      })
      if (result.kind === 'requires-second-factor' && result.tempToken) {
        return {
          kind: 'second-factor',
          tempToken: result.tempToken,
          secondFactors: result.secondFactors,
        }
      }
      if (result.kind !== 'success') {
        throw new Error(`Unexpected email-OTP verify result: ${result.kind}`)
      }
      return { kind: 'success' }
    },
    onSuccess: (outcome) => {
      if (outcome.kind === 'second-factor') {
        onSecondFactorRequired?.(outcome.tempToken, outcome.secondFactors)
        return
      }
      onSuccess?.()
    },
    onError: (error) => {
      onError?.(error)
    },
  })
}
