import { z } from 'zod'
import { PAYMENT_PROVIDERS } from '@/lib/billing-constants'
import type { PaymentAttemptStatus } from '@/lib/api-generated'

export const paginationSchema = z.object({
  page: z.number().int().min(0).optional(),
  page_size: z.number().int().min(1).max(100).optional(),
})

const baseLoginSearchSchema = z.object({
  redirect: z.string().optional(),
  clientId: z.string().optional(),
  oauthClientId: z.string().optional(),
  redirectUri: z.string().optional(),
  state: z.string().optional(),
  /**
   * Social-login second-factor handoff: when an OAuth provider callback matches
   * an account with enrolled TOTP or Passkey 2FA, the backend 302s here instead
   * of minting a downstream authorization code.
   */
  tempToken: z.string().optional(),
  secondFactors: z.string().optional(),
})

export const loginSearchSchema = baseLoginSearchSchema.extend({
  orgId: z.string().optional(),
  org_id: z.string().optional(),
  orgChallenge: z.string().optional(),
  org_challenge: z.string().optional(),
  enterpriseError: z.string().optional(),
  enterprise_error: z.string().optional(),
  client_id: z.string().optional(),
  codeChallenge: z.string().optional(),
  code_challenge: z.string().optional(),
  codeChallengeMethod: z.string().optional(),
  code_challenge_method: z.string().optional(),
  scope: z.string().optional(),
  nonce: z.string().optional(),
  /**
   * Failed consent-ticket handoff marker (set by the OAuth consent page): the
   * restored same-realm session cannot drive the pending OAuth flow, so the
   * root guard must let an authenticated visitor reach this login form for a
   * fresh login with the continuation params preserved.
   */
  consentTicketFailed: z.string().optional(),
})

/**
 * Search params carried on the OAuth consent route: the login continuation
 * tuple minus `redirect` (the pending flow's own redirect_uri plays that
 * role). The authorize endpoint 302s here with `clientId` naming the
 * first-party client used when an anonymous visitor is forwarded to login;
 * `oauthClientId`/`redirectUri`/`state` identify the pending third-party
 * flow.
 */
export const consentSearchSchema = baseLoginSearchSchema
  .omit({
    redirect: true,
    tempToken: true,
    secondFactors: true,
  })
  .extend({
    consentTicket: z.string().optional(),
  })

export const usersSearchSchema = z.object({
  page: z.number().int().min(0).optional(),
  pageSize: z.number().int().min(1).max(100).optional(),
  email: z.string().optional(),
  // Full phone number (exact match after server-side normalization); any
  // writing form is accepted — the server normalizes, the client never
  // format-checks (DEC-phone-login-004).
  phone: z.string().optional(),
  status: z.enum(['wait_verified', 'normal', 'forbidden', 'deleted']).optional(),
})

export const realmsSearchSchema = z.object({
  page: z.number().int().min(0).optional(),
  pageSize: z.number().int().min(1).max(100).optional(),
  search: z.string().optional(),
  sortBy: z.string().optional(),
  sortOrder: z.enum(['asc', 'desc']).optional(),
})

export const clientAppsSearchSchema = z.object({
  page: z.number().int().min(0).optional(),
  pageSize: z.number().int().min(1).max(100).optional(),
})

export const auditSearchSchema = z.object({
  page: z.number().int().min(0).optional(),
  pageSize: z.number().int().min(1).max(100).optional(),
  category: z.string().optional(),
  action: z.string().optional(),
  actorId: z.string().optional(),
  startTime: z.string().optional(),
  endTime: z.string().optional(),
})

export const apiKeysSearchSchema = z.object({
  page: z.number().int().min(0).optional(),
  pageSize: z.number().int().min(1).max(100).optional(),
})

export const webhooksSearchSchema = z.object({
  page: z.number().int().min(0).optional(),
  pageSize: z.number().int().min(1).max(100).optional(),
})

export const resetPasswordSearchSchema = z.object({
  code: z.string().min(1),
})

// `code` stays optional: the confirm page renders an invalid-link state when
// it is missing (e.g. dropped by the login redirect) instead of letting
// validateSearch throw the route into its error boundary.
export const changeEmailSearchSchema = z.object({
  code: z.string().optional(),
})

/**
 * Search params for the purchase-points page. The payment provider redirects
 * back here with `attemptId` (so the page can resume polling) and `status`
 * (`success` for a completed checkout bounce, `cancel` for a Stripe cancel
 * bounce — Creem has no cancel_url). Payment status itself is confirmed via
 * webhook; these params only drive the UX bounce. `wechatOpenid` is the
 * caller-provided openid required for WeChat JSAPI payment inside WeChat
 * (e.g. appended by a WeChat official-account menu link); without it the
 * in-WeChat flow refuses to order instead of falling back to a QR.
 */
export const purchasePointsSearchSchema = z.object({
  attemptId: z.string().uuid().optional(),
  status: z.enum(['success', 'cancel']).optional(),
  wechatOpenid: z.string().min(1).optional(),
})

export const purchaseHistorySearchSchema = z.object({
  attemptId: z.string().uuid().optional(),
})

/**
 * Payment-attempt statuses the admin orders page can filter on. Typed against
 * the generated `PaymentAttemptStatus` union so a backend status change fails
 * compilation here instead of silently dropping from the filter dropdown.
 */
export const orderStatuses = [
  'Pending',
  'RequiresAction',
  'Succeeded',
  'Failed',
  'Cancelled',
  'Expired',
] as const satisfies readonly PaymentAttemptStatus[]

/**
 * Search params for the admin orders page. The provider filter derives from
 * `PAYMENT_PROVIDERS` (the same source the filter dropdown renders from), so
 * route validation can never reject the dropdown's own values.
 */
export const orderSearchSchema = z.object({
  search: z.string().trim().optional(),
  provider: z.enum(Object.values(PAYMENT_PROVIDERS)).optional(),
  status: z.enum(orderStatuses).optional(),
  refunded: z.boolean().optional(),
  page: z.number().int().positive().optional(),
  orderId: z.string().uuid().optional(),
})
export type OrderSearch = z.infer<typeof orderSearchSchema>

export type ResetPasswordSearchParams = z.infer<typeof resetPasswordSearchSchema>
export type ChangeEmailSearchParams = z.infer<typeof changeEmailSearchSchema>
export type PaginationParams = z.infer<typeof paginationSchema>
export type LoginSearchParams = z.infer<typeof loginSearchSchema>
export type ConsentSearchParams = z.infer<typeof consentSearchSchema>
export type UsersSearchParams = z.infer<typeof usersSearchSchema>
export type RealmsSearchParams = z.infer<typeof realmsSearchSchema>
export type ClientAppsSearchParams = z.infer<typeof clientAppsSearchSchema>
export type AuditSearchParams = z.infer<typeof auditSearchSchema>
export type ApiKeysSearchParams = z.infer<typeof apiKeysSearchSchema>
export type WebhooksSearchParams = z.infer<typeof webhooksSearchSchema>
export type PurchasePointsSearchParams = z.infer<typeof purchasePointsSearchSchema>

export const employeeGroupDetailSearchSchema = z.object({
  page: z.coerce.number().int().positive().catch(1),
})
export const employeeGroupsSearchSchema = employeeGroupDetailSearchSchema.extend({
  search: z.string().optional(),
})
export const samlContinueSearchSchema = z.object({
  tx: z.string().optional(),
  error: z.string().optional(),
  passive: z.coerce.string().optional(),
})
