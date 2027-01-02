import { useCallback, useEffect, useState } from 'react'
import { useMutation } from '@tanstack/react-query'
import {
  handleBeginReauth,
  handleVerifyReauth,
  type ReauthFactor,
  type TargetOperation,
} from '@/lib/api-generated'
import { prepareRequestOptions, serializeAssertion } from '@/lib/passkey-utils'
import { resolveApiError } from '@/lib/error-utils'
import { m } from '@/paraglide/messages'

// Shared multi-factor reauth state machine (US-SP-008): the hook owns the
// factor inventory, credential, passkey challenge, and failure copy; each
// consumer keeps its own step machine and the single-use ticket.

interface PasskeyChallenge {
  challengeToken: string
  options: unknown
}

export const CODE_LENGTH = 6

// Runtime narrowing for the begin response's factor list (raw generated
// call): an unknown factor kind would index a label record to undefined and
// crash the render instead of degrading.
const KNOWN_FACTORS: ReauthFactor[] = ['password', 'totp', 'passkey']

function narrowFactors(available: readonly string[]): ReauthFactor[] {
  return available.filter((f): f is ReauthFactor => KNOWN_FACTORS.includes(f as ReauthFactor))
}

export const PHONE_FACTOR_LABELS: Record<ReauthFactor, () => string> = {
  password: m['profile.phone_factor_password'],
  totp: m['profile.phone_factor_totp'],
  passkey: m['profile.phone_factor_passkey'],
}

export const DEFAULT_STRONG_FACTORS: readonly string[] = ['totp', 'passkey']

/**
 * Effective factors for a reauth probe: with app-level MFA required, password
 * is excluded (strong defaults when missing); otherwise the server list passes
 * through — an empty probe list is stale and treated as unrestricted.
 */
export function strongReauthFactors(
  allowed: readonly string[] | undefined,
  mfaRequired: boolean
): readonly string[] | undefined {
  if (!mfaRequired) return allowed && allowed.length > 0 ? allowed : undefined
  return (allowed ?? DEFAULT_STRONG_FACTORS).filter((f) => f !== 'password')
}

export type ReauthPhase =
  | 'idle' // begin not started yet (surfaces that gate begin behind a confirm step)
  | 'loading' // first begin in flight
  | 'ready' // factors fetched; form usable (stays during re-begins so the form doesn't flash)
  | 'no-factors'
  | 'begin-error'

export type ReauthBeginFailure = 'response-error' | 'network-error' | 'no-factors'

/** Failure copy that differs per surface (phone vs email message families). */
export interface ReauthCopy {
  verifyFailed: () => string
  totpRequired: () => string
}

export interface UseReauthFactorsOptions {
  targetOperation: TargetOperation
  /** Receives the single-use ticket right after a factor verifies. */
  onVerified: (reauthToken: string) => void
  copy: ReauthCopy
  allowedFactors?: readonly string[]
  /** Whether begin fires on mount; phone-unbind begins from its confirm step. */
  beginOnMount?: boolean
  /**
   * When set, begin failures never switch the phase — the consumer renders
   * them itself (phone-unbind keeps its current surface with an inline error).
   */
  onBeginFailure?: (kind: ReauthBeginFailure) => void
}

function verifyFailureMessage(
  copy: ReauthCopy,
  factor: ReauthFactor,
  status: number | undefined
): string {
  switch (status) {
    case 401:
      return factor === 'password' ? m['reauth.wrong_password']() : copy.verifyFailed()
    case 409:
      return m['reauth.expired']()
    default:
      return m['reauth.failed']()
  }
}

export function useReauthFactors({
  targetOperation,
  onVerified,
  copy,
  allowedFactors,
  beginOnMount = true,
  onBeginFailure,
}: UseReauthFactorsOptions) {
  const [phase, setPhase] = useState<ReauthPhase>('idle')
  const [factors, setFactors] = useState<ReauthFactor[]>([])
  const [passkeyChallenge, setPasskeyChallenge] = useState<PasskeyChallenge | undefined>()
  const [selectedFactor, setSelectedFactor] = useState<ReauthFactor>('password')
  const [credential, setCredential] = useState('')
  const [error, setError] = useState<string | null>(null)

  const handleBeginFailure = (kind: ReauthBeginFailure) => {
    if (onBeginFailure) {
      setPhase((prev) => (prev === 'ready' ? prev : 'idle'))
      onBeginFailure(kind)
      return
    }
    setPhase(kind === 'no-factors' ? 'no-factors' : 'begin-error')
  }

  const beginMutation = useMutation({
    mutationFn: () => handleBeginReauth({ body: { targetOperation } }),
    // Flip the phase in onMutate (not a wrapper) so the mount effect only
    // calls the stable `mutate`; only the first begin shows a loading phase —
    // re-begins keep the current surface, retry pending rides beginPending.
    onMutate: () => {
      setError(null)
      setPhase((prev) => (prev === 'idle' ? 'loading' : prev))
    },
    onSuccess: (response) => {
      if (response.error) {
        handleBeginFailure('response-error')
        return
      }
      const available = narrowFactors(response.data?.availableFactors ?? []).filter(
        (f) => !allowedFactors || allowedFactors.includes(f)
      )
      if (available.length === 0) {
        handleBeginFailure('no-factors')
        return
      }
      setFactors(available)
      setPasskeyChallenge(
        (response.data?.challenge as PasskeyChallenge | undefined | null) ?? undefined
      )
      setSelectedFactor(available[0])
      setPhase('ready')
    },
    onError: () => handleBeginFailure('network-error'),
  })
  const begin = beginMutation.mutate

  const restart = useCallback(() => {
    setCredential('')
    begin()
  }, [begin])

  // Challenges and factor inventories are per-attempt and the previous ticket
  // is single-use, so every open/restart needs a fresh begin.
  useEffect(() => {
    if (beginOnMount) begin()
  }, [begin, beginOnMount])

  const verifyMutation = useMutation({
    mutationFn: (payload: {
      factor: ReauthFactor
      password?: string
      totpCode?: string
      passkeyAssertion?: { assertion: unknown; challengeToken: string }
    }) =>
      handleVerifyReauth({
        body: {
          targetOperation,
          factor: payload.factor,
          password: payload.password ?? null,
          totpCode: payload.totpCode ?? null,
          passkeyAssertion: payload.passkeyAssertion ?? null,
        },
      }),
    onSuccess: (response, payload) => {
      if (response.error) {
        setError(verifyFailureMessage(copy, payload.factor, resolveApiError(response.error).status))
        return
      }
      const token = response.data?.reauthToken
      if (!token) {
        setError(m['reauth.failed']())
        return
      }
      setError(null)
      setCredential('')
      onVerified(token)
    },
    onError: () => setError(m['reauth.failed']()),
  })

  const verifyPasskey = async () => {
    setError(null)
    if (!passkeyChallenge) {
      setError(copy.verifyFailed())
      return
    }
    try {
      const credential = await navigator.credentials.get(
        prepareRequestOptions(passkeyChallenge.options, 'optional')
      )
      if (!credential) return
      const assertion = serializeAssertion(credential as PublicKeyCredential)
      verifyMutation.mutate({
        factor: 'passkey',
        passkeyAssertion: {
          assertion,
          challengeToken: passkeyChallenge.challengeToken,
        },
      })
    } catch {
      // Dismissed native prompt = silent cancellation; verify failures surface via verifyMutation.
      return
    }
  }

  const submit = () => {
    setError(null)
    if (selectedFactor === 'passkey') {
      void verifyPasskey()
      return
    }
    if (credential.length === 0) {
      setError(
        selectedFactor === 'password' ? m['reauth.password_required']() : copy.totpRequired()
      )
      return
    }
    if (selectedFactor === 'totp') {
      verifyMutation.mutate({ factor: 'totp', totpCode: credential })
    } else {
      verifyMutation.mutate({ factor: 'password', password: credential })
    }
  }

  const selectFactor = (factor: string) => {
    setSelectedFactor(factor as ReauthFactor)
    setCredential('')
    setError(null)
  }

  return {
    phase,
    factors,
    selectedFactor,
    credential,
    setCredential,
    error,
    begin,
    restart,
    selectFactor,
    submit,
    beginPending: beginMutation.isPending,
    verifyPending: verifyMutation.isPending,
  }
}

export type ReauthFactors = ReturnType<typeof useReauthFactors>
