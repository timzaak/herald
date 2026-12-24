// SMS-OTP send/verify mutations over the Herald SDK. Send's 409 arrives as the
// SDK `conflict` branch; SMS has no auto-register consent branch (DEC-phone-login-001).

import { useMutation } from '@tanstack/react-query'
import { toast } from 'sonner'
import type { SmsOtpSendResponse } from '@/lib/api-generated'
import { ensureHeraldClient } from '@/lib/herald-client'
import { m } from '@/paraglide/messages'

export interface SmsOtpSendConflict {
  code: string
  message: string
}

export interface SmsOtpSendResult {
  data: SmsOtpSendResponse | null
  conflict: SmsOtpSendConflict | null
}

export interface UseSmsOtpSendMutationOptions {
  realmId: string
  onSuccess?: (result: SmsOtpSendResult) => void
  onError?: (error: unknown) => void
}

/** 409 is returned as data (conflict set), not thrown, so the form can branch without try/catch. */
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
    }): Promise<SmsOtpSendResult> => {
      const herald = ensureHeraldClient(realmId)
      herald.tokens.bindClientId(payload.clientId)
      const result = await herald.loginWithSmsOtp.send({
        phone: payload.phone,
        ...(payload.turnstileToken ? { turnstileToken: payload.turnstileToken } : {}),
      })
      if (result.kind === 'conflict') {
        return {
          data: null,
          conflict: {
            code: result.code,
            message: result.message,
          },
        }
      }
      return {
        data: {
          message: result.message,
          expiresInSeconds: result.expiresInSeconds,
          maskedPhone: result.maskedPhone,
        } as SmsOtpSendResponse,
        conflict: null,
      }
    },
    onSuccess: (result) => {
      if (result.data) {
        toast.success(m['auth.phone_otp.send_success']())
      }
      onSuccess?.(result)
    },
    onError: (error) => {
      onError?.(error)
    },
  })
}

export interface UseSmsOtpVerifyMutationOptions {
  realmId: string
  onSuccess?: () => void
  /** Verify answered `requires-second-factor`: no tokens issued; caller routes to the second-factor step. */
  onSecondFactorRequired?: (tempToken: string, secondFactors: string[]) => void
  /** Verify answered 409 `phone_not_registered` (account anonymized between send and verify). */
  onConflict?: (conflict: SmsOtpSendConflict) => void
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
  | { kind: 'conflict'; conflict: SmsOtpSendConflict }

/** On success the SDK applies the token set itself; onSuccess carries no payload (no PKCE branch). */
export function useSmsOtpVerifyMutation({
  realmId,
  onSuccess,
  onSecondFactorRequired,
  onConflict,
  onError,
}: UseSmsOtpVerifyMutationOptions) {
  return useMutation({
    mutationFn: async (payload: {
      phone: string
      code: string
      clientId: string
      turnstileToken?: string | null
    }): Promise<SmsOtpVerifyOutcome> => {
      const herald = ensureHeraldClient(realmId)
      herald.tokens.bindClientId(payload.clientId)
      const result = await herald.loginWithSmsOtp.verify({
        phone: payload.phone,
        code: payload.code,
        // Backend enforces Turnstile on verify too — send already consumed the phone-step token.
        ...(payload.turnstileToken ? { turnstileToken: payload.turnstileToken } : {}),
      })
      if (result.kind === 'requires-second-factor' && result.tempToken) {
        return {
          kind: 'second-factor',
          tempToken: result.tempToken,
          secondFactors: result.secondFactors,
        }
      }
      if (result.kind === 'conflict') {
        return { kind: 'conflict', conflict: { code: result.code, message: result.message } }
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
      if (outcome.kind === 'conflict') {
        onConflict?.(outcome.conflict)
        return
      }
      onSuccess?.()
    },
    onError: (error) => {
      onError?.(error)
    },
  })
}
