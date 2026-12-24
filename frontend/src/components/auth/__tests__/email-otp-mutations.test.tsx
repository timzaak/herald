// Tests the mutation logic layer at the network boundary via MSW (per testing.md:
// verify request bodies, not internal mock-call args). The form test mocks the SDK away.

import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest'
import { http, HttpResponse } from 'msw'
import { render, waitFor } from '@testing-library/react'
import { act } from 'react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { server } from '@/test/mocks/server'
import { getActiveHeraldClient } from '@/lib/herald-client'
import {
  useEmailOtpSendMutation,
  useEmailOtpVerifyMutation,
  type EmailOtpSendResult,
} from '../email-otp-mutations'
import type { BrowserTokenResponse, LegalAgreementSummary } from '@/lib/api-generated'

const API_BASE_URL = 'http://localhost:3000'
const SEND_URL = `${API_BASE_URL}/api/auth/:realmId/login/email-otp/send`
const VERIFY_URL = `${API_BASE_URL}/api/auth/:realmId/login/email-otp/verify`

interface SendProbePayload {
  email: string
  clientId: string
  turnstileToken?: string
  agreements?: Array<{ agreementType: string; versionId: string }>
}

function SendProbe({
  realmId,
  payload,
  onSuccess,
  onError,
}: {
  realmId: string
  payload: SendProbePayload
  onSuccess?: (result: EmailOtpSendResult) => void
  onError?: (error: unknown) => void
}) {
  const mutation = useEmailOtpSendMutation({ realmId, onSuccess, onError })
  return <button data-testid="send-probe" onClick={() => mutation.mutate(payload)} />
}

interface VerifyProbePayload {
  email: string
  code: string
  clientId: string
  agreements?: Array<{ agreementType: string; versionId: string }>
}

function VerifyProbe({
  realmId,
  payload,
  onSuccess,
  onError,
}: {
  realmId: string
  payload: VerifyProbePayload
  onSuccess?: () => void
  onError?: (error: unknown) => void
}) {
  const mutation = useEmailOtpVerifyMutation({ realmId, onSuccess, onError })
  return <button data-testid="verify-probe" onClick={() => mutation.mutate(payload)} />
}

function createTestQueryClient() {
  return new QueryClient({
    defaultOptions: {
      queries: { retry: false },
      mutations: { retry: false },
    },
  })
}

function renderProbe(ui: React.ReactNode) {
  const queryClient = createTestQueryClient()
  return render(<QueryClientProvider client={queryClient}>{ui}</QueryClientProvider>)
}

function clickProbe(testId: string) {
  return act(async () => {
    // Sequential renders may leave several probes mounted; click the LAST one.
    const nodes = document.querySelectorAll<HTMLButtonElement>(`[data-testid="${testId}"]`)
    nodes[nodes.length - 1]!.click()
  })
}

function makeSendResponse(overrides?: { expiresInSeconds?: number; message?: string }) {
  return {
    message: overrides?.message ?? 'Verification code sent',
    expiresInSeconds: overrides?.expiresInSeconds ?? 300,
  }
}

function makeAgreement(
  agreementType: string,
  versionId: string,
  versionNo: number
): LegalAgreementSummary {
  return {
    agreement_type: agreementType,
    version_id: versionId,
    version_no: versionNo,
    effective_at: '2026-06-30T00:00:00Z',
    title: null,
    summary: null,
  }
}

function makeBrowserTokenResponse(overrides?: Partial<BrowserTokenResponse>): BrowserTokenResponse {
  return {
    accessToken: 'at-abc',
    expiresIn: 3600,
    refreshExpiresIn: 86400,
    refreshToken: 'rt-def',
    tokenType: 'Bearer',
    ...overrides,
  }
}

beforeEach(() => {
  server.resetHandlers()
  // Token state lives in the Herald SDK client — reset it between cases.
  getActiveHeraldClient()?.tokens.clear()
})

afterEach(() => {
  vi.clearAllMocks()
})

describe('useEmailOtpSendMutation — payload composition', () => {
  it('posts the composed request body (clientId, email, turnstileToken, agreements) to the send endpoint', async () => {
    let capturedBody: Record<string, unknown> | undefined
    server.use(
      http.post(SEND_URL, async ({ request }) => {
        capturedBody = (await request.json()) as Record<string, unknown>
        return HttpResponse.json(makeSendResponse())
      })
    )

    renderProbe(
      <SendProbe
        realmId="realm-1"
        payload={{
          email: 'user@example.com',
          clientId: 'admin-web-console',
          turnstileToken: 'cf-token-xyz',
          agreements: [{ agreementType: 'terms_of_service', versionId: 'tos-v2' }],
        }}
      />
    )

    await clickProbe('send-probe')

    await waitFor(() => {
      expect(capturedBody).toBeDefined()
    })

    expect(capturedBody).toMatchObject({
      clientId: 'admin-web-console',
      email: 'user@example.com',
      turnstileToken: 'cf-token-xyz',
      agreements: [{ agreementType: 'terms_of_service', versionId: 'tos-v2' }],
    })
  })

  it('omits turnstileToken/agreements when not provided (no empty/null keys on the wire)', async () => {
    let capturedBody: Record<string, unknown> | undefined
    server.use(
      http.post(SEND_URL, async ({ request }) => {
        capturedBody = (await request.json()) as Record<string, unknown>
        return HttpResponse.json(makeSendResponse())
      })
    )

    renderProbe(
      <SendProbe
        realmId="realm-1"
        payload={{ email: 'user@example.com', clientId: 'admin-web-console' }}
      />
    )

    await clickProbe('send-probe')

    await waitFor(() => {
      expect(capturedBody).toBeDefined()
    })

    expect(capturedBody).toMatchObject({
      clientId: 'admin-web-console',
      email: 'user@example.com',
    })
    expect(capturedBody).not.toHaveProperty('turnstileToken')
    expect(capturedBody).not.toHaveProperty('agreements')
  })

  it('surfaces the 200 body (incl. expiresInSeconds) via onSuccess so the form can seed the resend countdown', async () => {
    server.use(
      http.post(SEND_URL, () => HttpResponse.json(makeSendResponse({ expiresInSeconds: 300 })))
    )

    const onResult = vi.fn<(result: EmailOtpSendResult) => void>()
    renderProbe(
      <SendProbe
        realmId="realm-1"
        payload={{ email: 'user@example.com', clientId: 'admin-web-console' }}
        onSuccess={onResult}
      />
    )

    await clickProbe('send-probe')

    await waitFor(() => {
      expect(onResult).toHaveBeenCalledTimes(1)
    })

    const result = onResult.mock.calls[0][0]
    expect(result.conflict).toBeNull()
    expect(result.data).not.toBeNull()
    expect(result.data?.expiresInSeconds).toBe(300)
    expect(result.data?.message).toBe('Verification code sent')
  })
})

describe('useEmailOtpSendMutation — 409 conflict classification', () => {
  it.each([
    {
      code: 'consent_required',
      label: 'consent_required exposes consentRequired=true + agreements list',
      body: {
        code: 'consent_required',
        consentRequired: true,
        agreements: [
          makeAgreement('terms_of_service', 'tos-v2', 2),
          makeAgreement('privacy_policy', 'privacy-v3', 3),
        ],
        message: 'consent required',
      },
      expectConsent: true,
    },
    {
      code: 'email_not_registered',
      label: 'email_not_registered exposes guidance message and no agreements',
      body: {
        code: 'email_not_registered',
        message: 'Please register first.',
      },
      expectConsent: false,
    },
  ] as const)('$label', async ({ body, expectConsent }) => {
    server.use(http.post(SEND_URL, () => HttpResponse.json(body, { status: 409 })))

    const onResult = vi.fn<(result: EmailOtpSendResult) => void>()
    renderProbe(
      <SendProbe
        realmId="realm-1"
        payload={{ email: 'user@example.com', clientId: 'admin-web-console' }}
        onSuccess={onResult}
      />
    )

    await clickProbe('send-probe')

    await waitFor(() => {
      expect(onResult).toHaveBeenCalledTimes(1)
    })

    const result = onResult.mock.calls[0][0]
    // 409 is surfaced as a non-null conflict, not thrown.
    expect(result.data).toBeNull()
    expect(result.conflict).not.toBeNull()
    expect(result.conflict?.code).toBe(body.code)

    if (expectConsent) {
      expect(result.conflict?.consentRequired).toBe(true)
      expect(result.conflict?.agreements).toEqual(body.agreements ?? null)
    } else {
      expect(result.conflict?.consentRequired).not.toBe(true)
      expect(result.conflict?.agreements).toBeNull()
      expect(result.conflict?.message).toBe('Please register first.')
    }
  })
})

describe('useEmailOtpSendMutation — non-conflict errors throw', () => {
  it('surfaces a 429 rate-limit via onError (not as a conflict)', async () => {
    server.use(
      http.post(SEND_URL, () =>
        HttpResponse.json({ message: 'Too many requests' }, { status: 429 })
      )
    )

    const onError = vi.fn<(error: unknown) => void>()
    renderProbe(
      <SendProbe
        realmId="realm-1"
        payload={{ email: 'u@e.com', clientId: 'admin-web-console' }}
        onError={onError}
      />
    )

    await clickProbe('send-probe')

    await waitFor(() => {
      expect(onError).toHaveBeenCalledTimes(1)
    })
    expect(onError.mock.calls[0][0]).toMatchObject({ message: 'Too many requests' })
  })

  it('surfaces an unrecognized 409 body (missing code/message) via onError, not as a conflict', async () => {
    server.use(
      http.post(SEND_URL, () =>
        HttpResponse.json({ unrelated: 'server-side-state' }, { status: 409 })
      )
    )

    const onError = vi.fn<(error: unknown) => void>()
    renderProbe(
      <SendProbe
        realmId="realm-1"
        payload={{ email: 'u@e.com', clientId: 'admin-web-console' }}
        onError={onError}
      />
    )

    await clickProbe('send-probe')

    await waitFor(() => {
      expect(onError).toHaveBeenCalledTimes(1)
    })
    expect(onError.mock.calls[0][0]).toMatchObject({ kind: 'api', status: 409 })
  })
})

describe('useEmailOtpVerifyMutation — payload composition + success handoff', () => {
  it('posts the composed verify body (clientId, email, code, agreements) to the verify endpoint', async () => {
    let capturedBody: Record<string, unknown> | undefined
    server.use(
      http.post(VERIFY_URL, async ({ request }) => {
        capturedBody = (await request.json()) as Record<string, unknown>
        return HttpResponse.json(makeBrowserTokenResponse())
      })
    )

    renderProbe(
      <VerifyProbe
        realmId="realm-1"
        payload={{
          email: 'user@example.com',
          code: '123456',
          clientId: 'admin-web-console',
          agreements: [{ agreementType: 'terms_of_service', versionId: 'tos-v2' }],
        }}
      />
    )

    await clickProbe('verify-probe')

    await waitFor(() => {
      expect(capturedBody).toBeDefined()
    })

    expect(capturedBody).toMatchObject({
      clientId: 'admin-web-console',
      email: 'user@example.com',
      code: '123456',
      agreements: [{ agreementType: 'terms_of_service', versionId: 'tos-v2' }],
    })

    // turnstileToken intentionally not asserted present: the type has an optional
    // artifact, but verify must NOT send it (only send forwards it).
    expect(capturedBody).not.toHaveProperty('turnstileToken')
  })

  it('applies the verify token set inside the Herald SDK and notifies onSuccess (no payload handoff)', async () => {
    server.use(
      http.post(VERIFY_URL, () =>
        HttpResponse.json(
          makeBrowserTokenResponse({
            accessToken: 'at-verify-success',
            refreshToken: 'rt-verify-success',
          })
        )
      )
    )

    const onSuccess = vi.fn<() => void>()
    renderProbe(
      <VerifyProbe
        realmId="realm-1"
        payload={{ email: 'user@example.com', code: '654321', clientId: 'admin-web-console' }}
        onSuccess={onSuccess}
      />
    )

    await clickProbe('verify-probe')

    await waitFor(() => {
      expect(onSuccess).toHaveBeenCalledTimes(1)
    })
    // The SDK applied the token set itself (DEC-js-sdk-013/014); the mutation hands up no token payload.
    expect(getActiveHeraldClient()?.tokens.getAccessToken()).toBe('at-verify-success')
    expect(getActiveHeraldClient()?.storage.getRefreshToken()).toBe('rt-verify-success')
  })

  it('surfaces a 401 (wrong/expired/exhausted) via onError so the form can retry vs resend', async () => {
    server.use(
      http.post(VERIFY_URL, () =>
        HttpResponse.json(
          { code: 'invalid_code', message: 'Invalid or expired code.' },
          { status: 401 }
        )
      )
    )

    const onError = vi.fn<(error: unknown) => void>()
    renderProbe(
      <VerifyProbe
        realmId="realm-1"
        payload={{ email: 'u@e.com', code: '000000', clientId: 'admin-web-console' }}
        onError={onError}
      />
    )

    await clickProbe('verify-probe')

    await waitFor(() => {
      expect(onError).toHaveBeenCalledTimes(1)
    })
    expect(onError.mock.calls[0][0]).toMatchObject({ message: 'Invalid or expired code.' })
  })
})
