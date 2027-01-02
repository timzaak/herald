import { listPortalApps } from '@/lib/api-generated'
import { samlCallbackOrigin } from '@/lib/enterprise-callback'
import { queryOptions, keepPreviousData, type QueryClient } from '@tanstack/react-query'
import { redirect } from '@tanstack/react-router'
import {
  listApps,
  listOrgs,
  listConnections,
  getConnection,
  orgLoginStatus,
  spMetadata,
  getPendingStatus,
  listUsers2,
  getUser,
  getUser2,
  listPermissions,
  getPermission,
  listRoles,
  getRole,
  getRolePermissions,
  getCurrentUserPermissions,
  getUserRoles,
  adminGetUserRoles,
  getEffectivePermissions,
  listRealmsPaginated,
  getRealm2,
  listClientApps,
  getClientApp,
  listEmailTemplates,
  listExternalMcpResources,
  listOauthConfigs,
  getOauthConfig,
  getPublicConfig,
  getTurnstileStatus,
  status2 as emailOtpStatus,
  status3 as passkeyStatus,
  phoneLoginStatus,
  userPhoneStatus,
  smsStatus,
  getSmsRoutingConfig,
  getRealmPhoneLoginConfig,
  ldapStatus,
  listRealmConfigsByType,
  getSignupStatus,
  getProfile,
  listUserAttributeDefinitions,
  getUserAttributes,
  getMyAttributes,
  handleGetTotpStatus,
  handleListPasskeyCredentials,
  handleGetRealmPasskeyConfig,
  handleGetRealmEmailOtpConfig,
  handleGetWhiteLabelConfig,
  handleGetCustomDomainConfig,
  listMySubscriptions,
  listWallets,
  getWallet,
  listTransactions,
  listUserTransactions,
  listUserWallets,
  getRegistrationRules,
  upsertRegistrationRules,
  getPaymentAttemptStatus,
  listPaymentProviders,
  listPurchaseOptions,
  listOrders,
  orderDetail,
  getPurchaseHistory,
  listAuditEvents,
  getAuditEvent,
  getDashboardStats,
  getPaymentStats,
  getPointsConsumptionStats,
  emailStatus,
  listApiKeys,
  getApiKey,
  listWebhookSubscriptions,
  getWebhookSubscription,
  adminGetApiKeyRoles,
  adminUpdateApiKeyRoles,
  getEntitlementMapping,
  getSubscription,
  listCreditBucketsHandler,
  getCreditBucketHandler,
  getBucketOverviewHandler,
  listAgreements,
  getAgreement,
  getConsentStatus,
  recordConsent,
  deleteAccount,
  changeEmailConfirm,
  listUserSessions,
  adminListAgreements,
  adminPublishCustom,
  adminRevertToDefault,
  adminGetDraft,
  adminSaveDraft,
  adminPublishFromDraft,
  adminDiscardDraft,
  adminGetVersion,
  adminGetLegalSettings,
  adminUpdateLegalSettings,
  getFeatureAvailability,
  getUserFeatureAvailability,
  getSubscriptionHistory as getSubscriptionHistoryApi,
  listSubscriptionHistory,
} from '@/lib/api-generated'
import { handleApiResponse } from '@/lib/api-utils'
import { ApiResponseError, resolveApiError } from '@/lib/error-utils'
import { obtainReauthToken } from '@/lib/reauth-flow'
import { FIRST_PARTY_CLIENT_ID } from '@/lib/constants/auth-constants'
import type {
  OAuthConfigResponse,
  PaymentAttemptStatusResponse,
  PointsWalletResponse,
  ListEntitlementMappingsResponses,
  EntitlementMappingResponse,
  SubscriptionListResponse,
  SubscriptionDetailResponse,
  PurchaseOptionListResponse,
  PurchaseHistoryResponse,
  BucketResponse,
  BucketDetailResponse,
  BucketOverviewResponse,
  ListWalletsByBucketResponse,
  UpsertRegistrationRulesRequest,
  RegistrationRulesResponse,
  LegalAgreementSummary,
  ConsentStatusItem,
  RecordConsentRequest,
  PublishCustomRequest,
  PublishVersionResponse,
  LegalAgreementDraftResponse,
  SaveDraftRequest,
  WhiteLabelConfigStateResponse,
  CustomDomainConfigStateResponse,
  UserSessionResponse,
  FeatureAvailabilityResponse as GeneratedFeatureAvailabilityResponse,
  UserFeatureAvailabilityResponse,
  UserStatus,
  TransactionType,
  UserAttributeDefinitionDto,
  UserAttributeEntryDto,
} from '@/lib/api-generated'
import type {
  HistoryFilters,
  SingleSubscriptionHistoryResponse,
  GlobalSubscriptionHistoryResponse,
} from '@/types/billing'
import { TIME_CONSTANTS, QUERY_KEYS, QUERY_TIMING, DEFAULT_PAGE_SIZE } from '@/lib/constants'
import { client } from '@/lib/api-generated/client.gen'

function handleApiErrorWithStatus(error: unknown): never {
  throw error instanceof ApiResponseError ? error : new ApiResponseError(error)
}

const { GC_TIME_5_MIN, RETRY_COUNT, STALE_TIME_2_MIN, STALE_TIME_5_MIN } = QUERY_TIMING
const GC_TIME_10_MIN = 10 * 60 * 1000

const isClientError = (error: unknown): boolean => {
  const status = resolveApiError(error).status
  return status !== undefined && status >= 400 && status < 500
}

const clientErrorRetry = (failureCount: number, error: unknown): boolean => {
  if (isClientError(error)) return false
  return failureCount < RETRY_COUNT
}

export const queryKeys = {
  eic: (realmId: string) => [QUERY_KEYS.EIC, realmId] as const,
  enterpriseApps: (realm: string) => [QUERY_KEYS.ENTERPRISE_IDENTITY_APPS, realm] as const,
  enterpriseOrgs: (realm: string, app: string) =>
    [QUERY_KEYS.ENTERPRISE_IDENTITY_ORGS, realm, app] as const,
  enterpriseConnections: (realm: string, app: string, org: string) =>
    [QUERY_KEYS.ENTERPRISE_IDENTITY_CONNECTIONS, realm, app, org] as const,
  enterpriseDetail: (realm: string, app: string, org: string, protocol: string) =>
    [QUERY_KEYS.ENTERPRISE_IDENTITY_CONNECTION_DETAIL, realm, app, org, protocol] as const,
  enterpriseEntry: (realm: string, org: string, client: string) =>
    [QUERY_KEYS.ENTERPRISE_LOGIN_ENTRY, realm, org, client] as const,
  enterprisePending: (realm: string, token: string) =>
    [QUERY_KEYS.ENTERPRISE_PENDING_CHALLENGE, realm, token] as const,
  publicConfig: (realmId: string) => [QUERY_KEYS.PUBLIC_CONFIG, realmId] as const,
  realms: (filters: Record<string, unknown>) => [QUERY_KEYS.REALMS, filters] as const,
  realmsList: () => [QUERY_KEYS.REALMS] as const,
  realm: (realmId: string | null) => [QUERY_KEYS.REALM, realmId] as const,
  users: (realmId: string, filters: Record<string, unknown>) =>
    [QUERY_KEYS.USERS, realmId, filters] as const,
  usersList: (realmId: string) => [QUERY_KEYS.USERS, realmId] as const,
  userAttributeDefinitions: (realmId: string) =>
    [QUERY_KEYS.USER_ATTRIBUTE_DEFINITIONS, realmId] as const,
  userAttributes: (realmId: string, userId: string) =>
    [QUERY_KEYS.USER_ATTRIBUTES, realmId, userId] as const,
  myUserAttributes: () => [QUERY_KEYS.MY_USER_ATTRIBUTES] as const,
  user: (realmId: string, userId: string) => [QUERY_KEYS.USER, realmId, userId] as const,
  adminUser: (realmId: string, userId: string) =>
    [QUERY_KEYS.USER, realmId, 'admin', userId] as const,
  permissions: (realmId: string) => [QUERY_KEYS.PERMISSIONS, realmId] as const,
  permission: (realmId: string, permissionId: string) =>
    [QUERY_KEYS.PERMISSION, realmId, permissionId] as const,
  roles: (realmId: string) => [QUERY_KEYS.ROLES, realmId] as const,
  role: (realmId: string, roleId: string) => [QUERY_KEYS.ROLE, realmId, roleId] as const,
  rolePermissions: (realmId: string, roleId: string) =>
    [QUERY_KEYS.ROLE_PERMISSIONS, realmId, roleId] as const,
  adminUserRoles: (realmId: string, userId: string) =>
    [QUERY_KEYS.ADMIN_USER_ROLES, realmId, userId] as const,
  adminUserEffectivePermissions: (realmId: string, userId: string) =>
    [QUERY_KEYS.ADMIN_USER_EFFECTIVE_PERMISSIONS, realmId, userId] as const,
  userSessions: (realmId: string, userId: string) =>
    [QUERY_KEYS.USER_SESSIONS, realmId, userId] as const,
  clientApps: (realmId: string, filters: Record<string, unknown>) =>
    [QUERY_KEYS.CLIENT_APPS, realmId, filters] as const,
  clientAppsList: (realmId: string) => [QUERY_KEYS.CLIENT_APPS, realmId] as const,
  clientAppDetails: (realmId: string) => [QUERY_KEYS.CLIENT_APP, realmId] as const,
  clientApp: (realmId: string, id: string) => [QUERY_KEYS.CLIENT_APP, realmId, id] as const,
  externalMcpResources: (realmId: string) => [QUERY_KEYS.EXTERNAL_MCP_RESOURCES, realmId] as const,
  oauthConfigs: (realmId: string) => [QUERY_KEYS.OAUTH_CONFIGS, realmId] as const,
  oauthConfig: (realmId: string, providerType: string) =>
    [QUERY_KEYS.OAUTH_CONFIGS, realmId, providerType] as const,
  profile: () => [QUERY_KEYS.PROFILE] as const,
  totpStatus: () => [QUERY_KEYS.TOTP_STATUS] as const,
  passkeyList: () => [QUERY_KEYS.PASSKEY_LIST] as const,
  passkeyRealmConfig: (realmId: string) => [QUERY_KEYS.PASSKEY_REALM_CONFIG, realmId] as const,
  emailOtpRealmConfig: (realmId: string) => [QUERY_KEYS.EMAIL_OTP_REALM_CONFIG, realmId] as const,
  whiteLabelRealmConfig: (realmId: string) =>
    [QUERY_KEYS.WHITE_LABEL_REALM_CONFIG, realmId] as const,
  customDomainRealmConfig: (realmId: string) =>
    [QUERY_KEYS.CUSTOM_DOMAIN_REALM_CONFIG, realmId] as const,
  turnstileStatus: (realmId: string, clientId: string) =>
    [QUERY_KEYS.TURNSTILE_STATUS, realmId, clientId] as const,
  emailOtpStatus: (realmId: string) => [QUERY_KEYS.EMAIL_OTP_STATUS, realmId] as const,
  phoneLoginStatus: (realmId: string, clientId?: string) =>
    clientId
      ? ([QUERY_KEYS.PHONE_LOGIN_STATUS, realmId, clientId] as const)
      : ([QUERY_KEYS.PHONE_LOGIN_STATUS, realmId] as const),
  userPhoneStatus: () => [QUERY_KEYS.USER_PHONE_STATUS] as const,
  smsStatus: (realmId: string) => [QUERY_KEYS.SMS_STATUS, realmId] as const,
  smsRouting: (realmId: string) => [QUERY_KEYS.SMS_ROUTING, realmId] as const,
  phoneLoginRealmConfig: (realmId: string) =>
    [QUERY_KEYS.PHONE_LOGIN_REALM_CONFIG, realmId] as const,
  passkeyStatus: (realmId: string) => [QUERY_KEYS.PASSKEY_STATUS, realmId] as const,
  ldapStatus: (realmId: string) => [QUERY_KEYS.LDAP_STATUS, realmId] as const,
  ldapRealmConfig: (realmId: string) => [QUERY_KEYS.LDAP_REALM_CONFIG, realmId] as const,
  signupStatus: (realmId: string) => [QUERY_KEYS.SIGNUP_STATUS, realmId] as const,
  subscriptionDetails: (realmId: string, subscriptionId: string) =>
    [QUERY_KEYS.SUBSCRIPTION_DETAILS, realmId, subscriptionId] as const,
  subscriptionHistory: (realmId: string, subscriptionId: string) =>
    [QUERY_KEYS.SUBSCRIPTION_HISTORY, realmId, subscriptionId] as const,
  globalSubscriptionHistory: (
    realmId: string,
    filters: HistoryFilters,
    page: number,
    pageSize: number
  ) => [QUERY_KEYS.GLOBAL_SUBSCRIPTION_HISTORY, realmId, filters, page, pageSize] as const,
  userSubscriptions: (realmId: string, page: number) =>
    [QUERY_KEYS.USER_SUBSCRIPTIONS, realmId, page] as const,
  pointsWallets: (realmId: string, filters: Record<string, unknown>) =>
    [QUERY_KEYS.POINTS_WALLETS, realmId, filters] as const,
  pointsWallet: (realmId: string, userId: string) =>
    [QUERY_KEYS.POINTS_WALLET, realmId, userId] as const,
  pointsTransactions: (realmId: string, filters: Record<string, unknown>) =>
    [QUERY_KEYS.POINTS_TRANSACTIONS, realmId, filters] as const,
  userPointsTransactions: (filters: Record<string, unknown>) =>
    [QUERY_KEYS.USER_POINTS_TRANSACTIONS, filters] as const,
  userPointsWallets: () => [QUERY_KEYS.USER_POINTS_WALLETS] as const,
  registrationRules: (realmId: string) => [QUERY_KEYS.REGISTRATION_RULES, realmId] as const,
  realmConfigs: (realmId: string) => [QUERY_KEYS.REALM_CONFIGS, realmId] as const,
  emailStatus: (realmId: string) => [QUERY_KEYS.EMAIL_STATUS, realmId] as const,
  emailTemplates: (realmId: string) => [QUERY_KEYS.EMAIL_TEMPLATES, realmId] as const,
  userRoles: () => [QUERY_KEYS.USER_ROLES] as const,
  purchaseOptions: (realmId: string, clientAppId: string) =>
    [QUERY_KEYS.PURCHASE_OPTIONS, realmId, clientAppId] as const,
  purchaseHistory: (realmId: string, filters: Record<string, unknown>) =>
    [QUERY_KEYS.PURCHASE_HISTORY, realmId, filters] as const,
  paymentAttemptStatus: (realmId: string, attemptId: string) =>
    [QUERY_KEYS.PAYMENT_ATTEMPT_STATUS, realmId, attemptId] as const,
  paymentOrders: (realmId: string, filters: Record<string, unknown>) =>
    [QUERY_KEYS.PAYMENT_ORDERS, realmId, filters] as const,
  paymentOrder: (realmId: string, orderId: string) =>
    [QUERY_KEYS.PAYMENT_ORDER, realmId, orderId] as const,
  paymentProviders: (realmId: string) => [QUERY_KEYS.PAYMENT_PROVIDERS, realmId] as const,
  audit: (realmId: string, filters?: Record<string, unknown>) =>
    [QUERY_KEYS.AUDIT_EVENTS, realmId, filters ?? {}] as const,
  auditDetail: (realmId: string, eventId: string) =>
    [QUERY_KEYS.AUDIT_EVENT, realmId, eventId] as const,
  dashboardStats: (realmId: string) => [QUERY_KEYS.DASHBOARD_STATS, realmId] as const,
  paymentStats: (realmId: string, days: StatisticsWindow) =>
    [QUERY_KEYS.PAYMENT_STATS, realmId, days] as const,
  pointsConsumptionStats: (realmId: string, days: StatisticsWindow) =>
    [QUERY_KEYS.POINTS_CONSUMPTION_STATS, realmId, days] as const,
  featureAvailability: (realmId: string) => [QUERY_KEYS.FEATURE_AVAILABILITY, realmId] as const,
  userFeatureAvailability: () => [QUERY_KEYS.USER_FEATURE_AVAILABILITY] as const,
  apiKeys: (realmId: string, filters: { page?: number; pageSize?: number }) =>
    [QUERY_KEYS.API_KEYS, realmId, filters] as const,
  apiKeysList: (realmId: string) => [QUERY_KEYS.API_KEYS, realmId] as const,
  apiKey: (realmId: string, id: string) => [QUERY_KEYS.API_KEY, realmId, id] as const,
  apiKeyRoles: (realmId: string, apiKeyId: string) =>
    [QUERY_KEYS.API_KEY_ROLES, realmId, apiKeyId] as const,
  webhooks: (realmId: string, filters: { page?: number; pageSize?: number }) =>
    [QUERY_KEYS.WEBHOOKS, realmId, filters] as const,
  webhooksList: (realmId: string) => [QUERY_KEYS.WEBHOOKS, realmId] as const,
  webhook: (realmId: string, subscriptionId: string) =>
    [QUERY_KEYS.WEBHOOK, realmId, subscriptionId] as const,
  entitlementMappings: (realmId: string, filters: Record<string, unknown>) =>
    [QUERY_KEYS.ENTITLEMENT_MAPPINGS, realmId, filters] as const,
  entitlementMapping: (realmId: string, mappingId: string) =>
    [QUERY_KEYS.ENTITLEMENT_MAPPING, realmId, mappingId] as const,
  subscriptions: (realmId: string, filters: Record<string, unknown>) =>
    [QUERY_KEYS.ADMIN_SUBSCRIPTIONS, realmId, filters] as const,
  adminSubscription: (realmId: string, subscriptionId: string) =>
    [QUERY_KEYS.ADMIN_SUBSCRIPTION, realmId, subscriptionId] as const,
  creditBucketsList: (realmId: string) => [QUERY_KEYS.CREDIT_BUCKETS, realmId] as const,
  creditBucket: (realmId: string, bucketId: string) =>
    [QUERY_KEYS.CREDIT_BUCKETS, realmId, bucketId] as const,
  creditBucketOverview: (realmId: string) => [QUERY_KEYS.CREDIT_BUCKET_OVERVIEW, realmId] as const,
  walletsByBucket: (realmId: string) => [QUERY_KEYS.WALLETS_BY_BUCKET, realmId] as const,
  legalAgreements: (realmId: string) => [QUERY_KEYS.LEGAL_AGREEMENTS, realmId] as const,
  legalAgreement: (realmId: string, agreementType: string, locale?: string) =>
    [QUERY_KEYS.LEGAL_AGREEMENT, realmId, agreementType, locale] as const,
  consentStatus: (realmId: string) => [QUERY_KEYS.CONSENT_STATUS, realmId] as const,
  legalAdminAgreements: (realmId: string) => [QUERY_KEYS.LEGAL_ADMIN_AGREEMENTS, realmId] as const,
  legalSettings: (realmId: string) =>
    [QUERY_KEYS.LEGAL_ADMIN_AGREEMENTS, realmId, 'settings'] as const,
  legalDraft: (realmId: string, agreementType: string) =>
    [QUERY_KEYS.LEGAL_DRAFT, realmId, agreementType] as const,
  legalVersion: (realmId: string, versionId: string) =>
    [QUERY_KEYS.LEGAL_AGREEMENT, realmId, versionId] as const,
}

/**
 * Invalidate every user-attribute query family for `realmId`. The value
 * faces embed definition fields in their entries — a definition change
 * (create/update/delete) must also punch through the per-user value caches,
 * or the staleTime window keeps rendering the stale definitions (and saves
 * would hit attribute_undeclared).
 */
export function invalidateUserAttributeCaches(queryClient: QueryClient, realmId: string) {
  void queryClient.invalidateQueries({ queryKey: queryKeys.userAttributeDefinitions(realmId) })
  void queryClient.invalidateQueries({ queryKey: [QUERY_KEYS.USER_ATTRIBUTES, realmId] })
  void queryClient.invalidateQueries({ queryKey: [QUERY_KEYS.MY_USER_ATTRIBUTES] })
}

const enterpriseRequest = () => ({
  throwOnError: true as const,
  signal: AbortSignal.timeout(15000),
})
const enterpriseRead = { retry: false, staleTime: 0, refetchOnWindowFocus: false } as const
export const enterpriseAppsOptions = (realm: string) =>
  queryOptions({
    ...enterpriseRead,
    queryKey: queryKeys.enterpriseApps(realm),
    queryFn: async () => (await listApps(enterpriseRequest())).data.apps,
  })
export const enterpriseOrgsOptions = (realm: string, clientAppId: string) =>
  queryOptions({
    ...enterpriseRead,
    queryKey: queryKeys.enterpriseOrgs(realm, clientAppId),
    enabled: !!clientAppId,
    queryFn: async () =>
      (
        await listOrgs({
          path: { clientAppId },
          ...enterpriseRequest(),
        })
      ).data.orgs,
  })
export const enterpriseConnectionsOptions = (realm: string, clientAppId: string, orgId: string) =>
  queryOptions({
    ...enterpriseRead,
    queryKey: queryKeys.enterpriseConnections(realm, clientAppId, orgId),
    queryFn: async () =>
      (
        await listConnections({
          path: { clientAppId, orgId },
          ...enterpriseRequest(),
        })
      ).data,
  })
export const enterpriseDetailOptions = (
  realm: string,
  clientAppId: string,
  orgId: string,
  protocol: string
) =>
  queryOptions({
    ...enterpriseRead,
    refetchOnReconnect: false,
    queryKey: queryKeys.enterpriseDetail(realm, clientAppId, orgId, protocol),
    queryFn: async () =>
      (
        await getConnection({
          path: { clientAppId, orgId, protocol },
          ...enterpriseRequest(),
        })
      ).data,
  })
export const enterpriseEntryOptions = (
  realmId: string,
  orgId: string,
  clientId: string,
  customDomain = false
) =>
  queryOptions({
    ...enterpriseRead,
    queryKey: queryKeys.enterpriseEntry(realmId, orgId, clientId),
    enabled: !!orgId && !!clientId,
    queryFn: async () => {
      const options = {
        path: { realmId, orgId },
        ...enterpriseRequest(),
      }
      const { data } = await orgLoginStatus({ ...options, query: { client_id: clientId } })
      if (!customDomain || !data.available || data.protocol !== 'saml')
        return { ...data, callbackOrigin: null }
      const xml = await spMetadata({ ...options, parseAs: 'text', redirect: 'error' })
      return { ...data, callbackOrigin: samlCallbackOrigin(xml.data, realmId, orgId) }
    },
  })
export const enterprisePendingOptions = (realm: string, challengeToken: string) =>
  queryOptions({
    ...enterpriseRead,
    queryKey: queryKeys.enterprisePending(realm, challengeToken),
    gcTime: 0,
    queryFn: async () =>
      (
        await getPendingStatus({
          path: { challengeToken },
          ...enterpriseRequest(),
        })
      ).data,
  })
export const publicConfigQueryOptions = (realmId: string) =>
  queryOptions({
    queryKey: queryKeys.publicConfig(realmId),
    queryFn: async () => {
      const response = await getPublicConfig({
        path: { realmId },
      })
      if (response.error) throw response.error
      return response.data
    },
    retry: RETRY_COUNT,
    staleTime: 0,
    refetchOnMount: 'always',
    refetchOnWindowFocus: true,
    gcTime: GC_TIME_10_MIN,
  })

/**
 * One-shot confirm of an email change, fired by the confirm page the mailed
 * link lands on. The underlying GET commits the change, so the cached result
 * is frozen: no retry, no refetch — a second attempt after success is a 400
 * (the code is consumed), and React Query's dedupe also keeps StrictMode's
 * double-mount from confirming twice in dev.
 */
export const changeEmailConfirmQueryOptions = (realmId: string, code: string) =>
  queryOptions({
    queryKey: ['change-email-confirm', realmId, code] as const,
    queryFn: async () => {
      const response = await changeEmailConfirm({
        path: { realmId, changeCode: code },
      })
      if (response.error) throw response.error
      return response.data
    },
    staleTime: Infinity,
    gcTime: Infinity,
    retry: false,
    refetchOnWindowFocus: false,
    refetchOnReconnect: false,
  })

export const realmQueryOptions = (realmId: string) =>
  queryOptions({
    queryKey: queryKeys.realm(realmId),
    queryFn: async () => handleApiResponse(await getRealm2({ path: { realmId } })),
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_5_MIN,
  })

export type FeatureAvailabilityResponse = GeneratedFeatureAvailabilityResponse

export const featureAvailabilityQueryOptions = (realmId: string) =>
  queryOptions({
    queryKey: queryKeys.featureAvailability(realmId),
    queryFn: async () => handleApiResponse(await getFeatureAvailability({})),
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_2_MIN,
    gcTime: GC_TIME_5_MIN,
  })

// Current user's feature availability (`GET /api/user/feature-availability`).
// Unlike the admin `featureAvailabilityQueryOptions`, this needs no
// billing/points view permission — only the `FeatureRead` token scope — so it
// is the right source for user-facing pages (e.g. the security page gating the
// passkey tab on `passkeyEnabled`).
export const userFeatureAvailabilityQueryOptions = queryOptions({
  queryKey: queryKeys.userFeatureAvailability(),
  queryFn: async () => handleApiResponse(await getUserFeatureAvailability()),
  retry: RETRY_COUNT,
  staleTime: STALE_TIME_2_MIN,
  gcTime: GC_TIME_5_MIN,
})

export async function requireFeature(
  queryClient: QueryClient,
  realmId: string,
  check: (features: FeatureAvailabilityResponse) => boolean,
  redirectOptions: { to: string; params?: Record<string, string>; search?: Record<string, unknown> }
) {
  const features = await queryClient.ensureQueryData(featureAvailabilityQueryOptions(realmId))
  if (!check(features)) {
    throw redirect(redirectOptions)
  }
}

export async function requireUserFeature(
  queryClient: QueryClient,
  check: (features: UserFeatureAvailabilityResponse) => boolean,
  redirectOptions: { to: string; params?: Record<string, string>; search?: Record<string, unknown> }
) {
  const features = await queryClient.ensureQueryData(userFeatureAvailabilityQueryOptions)
  if (!check(features)) {
    throw redirect(redirectOptions)
  }
}

export const realmsQueryOptions = (filters: {
  page?: number
  pageSize?: number
  search?: string
  sortBy?: string
  sortOrder?: string
}) =>
  queryOptions({
    queryKey: queryKeys.realms(filters),
    queryFn: async () =>
      handleApiResponse(
        await listRealmsPaginated({
          query: {
            page: filters.page ?? 0,
            pageSize: filters.pageSize ?? 20,
            search: filters.search,
            sortBy: filters.sortBy ?? 'created_at',
            sortOrder: filters.sortOrder ?? 'desc',
          },
        })
      ),
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_5_MIN,
  })

export const usersQueryOptions = (
  realmId: string,
  filters: {
    page?: number
    pageSize?: number
    email?: string
    phone?: string
    status?: string
  }
) =>
  queryOptions({
    queryKey: queryKeys.users(realmId, filters),
    queryFn: async () =>
      handleApiResponse(
        await listUsers2({
          query: {
            page: filters.page ?? 0,
            pageSize: filters.pageSize ?? 20,
            email: filters.email,
            phone: filters.phone,
            status: filters.status as UserStatus | undefined,
          },
        })
      ),
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_5_MIN,
  })

export const adminUsersQueryOptions = usersQueryOptions

export const userQueryOptions = (realmId: string, userId: string) =>
  queryOptions({
    queryKey: queryKeys.user(realmId, userId),
    queryFn: async () => handleApiResponse(await getUser({ path: { realmId, userId } })),
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_5_MIN,
  })

export const adminUserQueryOptions = (realmId: string, userId: string) =>
  queryOptions({
    queryKey: queryKeys.adminUser(realmId, userId),
    queryFn: async () => handleApiResponse(await getUser2({ path: { userId } })),
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_5_MIN,
  })

export const permissionsQueryOptions = (realmId: string) =>
  queryOptions({
    queryKey: queryKeys.permissions(realmId),
    queryFn: async () => handleApiResponse(await listPermissions({})),
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_5_MIN,
  })

export const adminPermissionsQueryOptions = permissionsQueryOptions

export const permissionQueryOptions = (realmId: string, permissionId: string) =>
  queryOptions({
    queryKey: queryKeys.permission(realmId, permissionId),
    queryFn: async () =>
      handleApiResponse(await getPermission({ path: { permissionDefinitionId: permissionId } })),
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_5_MIN,
  })

export const rolesQueryOptions = (realmId: string) =>
  queryOptions({
    queryKey: queryKeys.roles(realmId),
    // 不传 clientId：后端返回 realm 内全部 client 的角色（含第三方
    // client 角色），供角色页与授角选择器展示；传具体 clientId 才过滤。
    queryFn: async () => handleApiResponse(await listRoles({})),
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_5_MIN,
  })

export const adminRolesQueryOptions = rolesQueryOptions

export const roleQueryOptions = (realmId: string, roleId: string) =>
  queryOptions({
    queryKey: queryKeys.role(realmId, roleId),
    queryFn: async () => handleApiResponse(await getRole({ path: { roleId } })),
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_5_MIN,
  })

export const rolePermissionsQueryOptions = (realmId: string, roleId: string) =>
  queryOptions({
    queryKey: queryKeys.rolePermissions(realmId, roleId),
    queryFn: async () => handleApiResponse(await getRolePermissions({ path: { roleId } })),
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_5_MIN,
  })

export const userRolesQueryOptions = () =>
  queryOptions({
    queryKey: queryKeys.userRoles(),
    queryFn: async () => handleApiResponse(await getUserRoles()),
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_5_MIN,
  })

export const currentUserRolesQueryOptions = userRolesQueryOptions

export const currentUserPermissionsQueryOptions = () =>
  queryOptions({
    queryKey: [QUERY_KEYS.PERMISSIONS, 'current-user'] as const,
    queryFn: async () => handleApiResponse(await getCurrentUserPermissions()),
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_5_MIN,
  })

export const adminUserRolesQueryOptions = (realmId: string, userId: string) =>
  queryOptions({
    queryKey: queryKeys.adminUserRoles(realmId, userId),
    queryFn: async () =>
      adminGetUserRoles({
        path: { userId },
      }),
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_2_MIN,
  })

export const adminUserEffectivePermissionsQueryOptions = (realmId: string, userId: string) =>
  queryOptions({
    queryKey: queryKeys.adminUserEffectivePermissions(realmId, userId),
    queryFn: async () => handleApiResponse(await getEffectivePermissions({ path: { userId } })),
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_2_MIN,
  })

export const userSessionsQueryOptions = (realmId: string, userId: string) =>
  queryOptions({
    queryKey: queryKeys.userSessions(realmId, userId),
    queryFn: async () =>
      handleApiResponse(await listUserSessions({ path: { userId } })) as UserSessionResponse[],
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_2_MIN,
  })

export const clientAppsQueryOptions = (
  realmId: string,
  filters: {
    page?: number
    pageSize?: number
  }
) =>
  queryOptions({
    queryKey: queryKeys.clientApps(realmId, filters),
    queryFn: async () =>
      handleApiResponse(
        await listClientApps({
          query: {
            page: filters.page ?? 0,
            pageSize: filters.pageSize ?? 20,
          },
        })
      ),
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_5_MIN,
  })

export const clientAppQueryOptions = (realmId: string, id: string) =>
  queryOptions({
    queryKey: queryKeys.clientApp(realmId, id),
    queryFn: async () => handleApiResponse(await getClientApp({ path: { clientAppId: id } })),
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_5_MIN,
  })

// External MCP resource whitelist (GET /api/mcp-resources). No pagination:
// entries are admin-curated and few.
export const externalMcpResourcesQueryOptions = (realmId: string) =>
  queryOptions({
    queryKey: queryKeys.externalMcpResources(realmId),
    queryFn: async () => handleApiResponse(await listExternalMcpResources({})).items ?? [],
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_2_MIN,
  })

export const providerConfigsQueryOptions = (realmId: string) =>
  queryOptions({
    queryKey: queryKeys.oauthConfigs(realmId),
    queryFn: async () => {
      const response = await listOauthConfigs({})
      if (response.error) throw response.error
      return response.data as OAuthConfigResponse[]
    },
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_2_MIN,
    gcTime: GC_TIME_5_MIN,
  })

export const providerConfigQueryOptions = (realmId: string, providerType: string) =>
  queryOptions({
    queryKey: queryKeys.oauthConfig(realmId, providerType),
    queryFn: async () => {
      const response = await getOauthConfig({ path: { providerType } })
      if (response.error) throw response.error
      return response.data as OAuthConfigResponse
    },
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_2_MIN,
    gcTime: GC_TIME_5_MIN,
  })

export const profileQueryOptions = queryOptions({
  queryKey: queryKeys.profile(),
  queryFn: async () => {
    const response = await getProfile()
    if (response.error) throw response.error
    return response.data
  },
  retry: RETRY_COUNT,
  staleTime: STALE_TIME_5_MIN,
  gcTime: GC_TIME_10_MIN,
})

export const currentUserProfileQueryOptions = profileQueryOptions

// User attributes (user-attributes): the Settings-panel definition list,
// the user-edit-dialog value source (entry-embedded definitions — no
// dependency on the settings.view-gated list endpoint), and the
// self-service profile source.

export const userAttributeDefinitionsQueryOptions = (realmId: string) =>
  queryOptions({
    queryKey: queryKeys.userAttributeDefinitions(realmId),
    queryFn: async (): Promise<UserAttributeDefinitionDto[]> => {
      const response = await listUserAttributeDefinitions()
      if (response.error) throw response.error
      return response.data.definitions
    },
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_2_MIN,
    gcTime: GC_TIME_5_MIN,
  })

export const userAttributesQueryOptions = (realmId: string, userId: string, enabled: boolean) =>
  queryOptions({
    queryKey: queryKeys.userAttributes(realmId, userId),
    queryFn: async (): Promise<UserAttributeEntryDto[]> => {
      const response = await getUserAttributes({ path: { userId } })
      if (response.error) throw response.error
      return response.data.attributes
    },
    enabled,
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_2_MIN,
    gcTime: GC_TIME_5_MIN,
  })

export const myUserAttributesQueryOptions = queryOptions({
  queryKey: queryKeys.myUserAttributes(),
  queryFn: async (): Promise<UserAttributeEntryDto[]> => {
    const response = await getMyAttributes()
    if (response.error) throw response.error
    return response.data.attributes
  },
  retry: RETRY_COUNT,
  staleTime: STALE_TIME_2_MIN,
  gcTime: GC_TIME_5_MIN,
})

// `clientId` defaults to the first-party Client App: every non-login auth page
// (register/forgot-password/reset-password/verify-email) targets it, so they
// call this with a single `realmId` arg. Only `login.tsx` passes a resolved
// per-request clientId.
export const turnstileStatusQueryOptions = (
  realmId: string,
  clientId: string = FIRST_PARTY_CLIENT_ID
) =>
  queryOptions({
    queryKey: queryKeys.turnstileStatus(realmId, clientId),
    queryFn: async () => {
      const response = await getTurnstileStatus({
        path: { realmId },
        query: { clientId },
      })
      if (response.error) throw response.error
      return response.data
    },
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_2_MIN,
  })

export const emailOtpStatusQueryOptions = (realmId: string) =>
  queryOptions({
    queryKey: queryKeys.emailOtpStatus(realmId),
    queryFn: async () => {
      const response = await emailOtpStatus({ path: { realmId } })
      if (response.error) throw response.error
      return response.data
    },
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_2_MIN,
    gcTime: GC_TIME_5_MIN,
  })

// Fail-closed: the login entries render only on explicit `=== true` fields
// (mirrors emailOtp/passkey status gating). `clientId` scopes the status to the
// target client app's phone policy (OAuth flows pass `oauthClientId` first).
export const phoneLoginStatusQueryOptions = (realmId: string, clientId?: string) =>
  queryOptions({
    queryKey: queryKeys.phoneLoginStatus(realmId, clientId),
    queryFn: async () => {
      const response = await phoneLoginStatus({
        path: { realmId },
        ...(clientId ? { query: { clientId } } : {}),
      })
      if (response.error) throw response.error
      return response.data
    },
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_2_MIN,
    gcTime: GC_TIME_5_MIN,
  })

// Security-page phone binding state. `staleTime: 0`: never a stale entry
// decision. A deterministic 403 `phone_disabled_for_client` resolves to `null`
// without retrying — every phone surface then hides fail-closed.
export const userPhoneStatusQueryOptions = queryOptions({
  queryKey: queryKeys.userPhoneStatus(),
  queryFn: async () => {
    const response = await userPhoneStatus({})
    if (response.error) {
      const resolved = resolveApiError(response.error)
      if (resolved.status === 403 || resolved.code === 'phone_disabled_for_client') return null
      throw response.error
    }
    return response.data
  },
  retry: RETRY_COUNT,
  staleTime: 0,
  gcTime: GC_TIME_5_MIN,
})

// Requires `settings.view`; legacy single-channel tenants return
// `mode: 'legacy'` with empty lists. Focus refetches stay off: the routing
// panel's unsaved draft would be discarded by a remount — invalidation refreshes.
export const smsRoutingQueryOptions = (realmId: string) =>
  queryOptions({
    queryKey: queryKeys.smsRouting(realmId),
    queryFn: async () => {
      const response = await getSmsRoutingConfig({})
      if (response.error) throw response.error
      return response.data
    },
    retry: clientErrorRetry,
    refetchOnWindowFocus: false,
    staleTime: STALE_TIME_2_MIN,
    gcTime: GC_TIME_5_MIN,
  })

// Requires the `settings.view` permission.
export const smsStatusQueryOptions = (realmId: string) =>
  queryOptions({
    queryKey: queryKeys.smsStatus(realmId),
    queryFn: async () => {
      const response = await smsStatus({})
      if (response.error) throw response.error
      return response.data
    },
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_2_MIN,
  })

// Requires the `settings.view` permission.
export const phoneLoginRealmConfigQueryOptions = (realmId: string) =>
  queryOptions({
    queryKey: queryKeys.phoneLoginRealmConfig(realmId),
    queryFn: async () => {
      const response = await getRealmPhoneLoginConfig({ path: { realmId } })
      if (response.error) throw response.error
      return response.data
    },
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_2_MIN,
    gcTime: GC_TIME_5_MIN,
  })

export const passkeyStatusQueryOptions = (realmId: string) =>
  queryOptions({
    queryKey: queryKeys.passkeyStatus(realmId),
    queryFn: async () => {
      const response = await passkeyStatus({ path: { realmId } })
      if (response.error) throw response.error
      return response.data
    },
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_2_MIN,
    gcTime: GC_TIME_5_MIN,
  })

// Fail-closed: the login entry renders only on an explicit `enabled === true`.
export const ldapStatusQueryOptions = (realmId: string) =>
  queryOptions({
    queryKey: queryKeys.ldapStatus(realmId),
    queryFn: async () => {
      const response = await ldapStatus({ path: { realmId } })
      if (response.error) throw response.error
      return response.data
    },
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_2_MIN,
    gcTime: GC_TIME_5_MIN,
  })

// Fail-closed security gate: `staleTime: 0` so the enablement flag is never served stale.
export const signupStatusQueryOptions = (realmId: string) =>
  queryOptions({
    queryKey: queryKeys.signupStatus(realmId),
    queryFn: async () => {
      const response = await getSignupStatus({ path: { realmId } })
      if (response.error) throw response.error
      return response.data
    },
    retry: RETRY_COUNT,
    staleTime: 0,
    gcTime: GC_TIME_5_MIN,
  })

export const totpStatusQueryOptions = queryOptions({
  queryKey: queryKeys.totpStatus(),
  queryFn: async () => {
    const response = await handleGetTotpStatus()
    if (response.error) throw response.error
    return response.data
  },
  retry: RETRY_COUNT,
  staleTime: STALE_TIME_2_MIN,
  gcTime: GC_TIME_5_MIN,
})

export const passkeyListQueryOptions = queryOptions({
  queryKey: queryKeys.passkeyList(),
  queryFn: async () => {
    const response = await handleListPasskeyCredentials()
    if (response.error) throw response.error
    return response.data
  },
  retry: RETRY_COUNT,
  staleTime: STALE_TIME_2_MIN,
  gcTime: GC_TIME_5_MIN,
})

// Requires the `settings.view` permission.
export const passkeyRealmConfigQueryOptions = (realmId: string) =>
  queryOptions({
    queryKey: queryKeys.passkeyRealmConfig(realmId),
    queryFn: async () => {
      const response = await handleGetRealmPasskeyConfig({ path: { realmId } })
      if (response.error) throw response.error
      return response.data
    },
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_2_MIN,
    gcTime: GC_TIME_5_MIN,
  })

// Requires the `settings.view` permission.
export const emailOtpRealmConfigQueryOptions = (realmId: string) =>
  queryOptions({
    queryKey: queryKeys.emailOtpRealmConfig(realmId),
    queryFn: async () => {
      const response = await handleGetRealmEmailOtpConfig({ path: { realmId } })
      if (response.error) throw response.error
      return response.data
    },
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_2_MIN,
    gcTime: GC_TIME_5_MIN,
  })

// Requires `settings.view`. `bind_password` is masked server-side; only row existence matters.
export const ldapRealmConfigQueryOptions = (realmId: string) =>
  queryOptions({
    queryKey: queryKeys.ldapRealmConfig(realmId),
    queryFn: async () => {
      const response = await listRealmConfigsByType({ path: { configType: 'ldap' } })
      if (response.error) throw response.error
      return response.data
    },
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_2_MIN,
    gcTime: GC_TIME_5_MIN,
  })

// Requires the `settings.view` permission.
export const whiteLabelRealmConfigQueryOptions = (realmId: string) =>
  queryOptions({
    queryKey: queryKeys.whiteLabelRealmConfig(realmId),
    queryFn: async () => {
      const response = await handleGetWhiteLabelConfig({ path: { realmId } })
      if (response.error) throw response.error
      return response.data as WhiteLabelConfigStateResponse
    },
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_2_MIN,
    gcTime: GC_TIME_5_MIN,
  })

// Requires the `settings.view` permission.
export const customDomainRealmConfigQueryOptions = (realmId: string) =>
  queryOptions({
    queryKey: queryKeys.customDomainRealmConfig(realmId),
    queryFn: async () => {
      const response = await handleGetCustomDomainConfig({ path: { realmId } })
      if (response.error) throw response.error
      return response.data as CustomDomainConfigStateResponse
    },
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_2_MIN,
    gcTime: GC_TIME_5_MIN,
  })

export const subscriptionDetailsQueryOptions = <TData>(
  realmId: string,
  subscriptionId: string,
  getCurrentState: () => TData | undefined
) =>
  queryOptions({
    queryKey: queryKeys.subscriptionDetails(realmId, subscriptionId),
    queryFn: async () => getCurrentState(),
    staleTime: STALE_TIME_2_MIN,
  })

export const userSubscriptionsQueryOptions = (realmId: string, page: number) =>
  queryOptions({
    queryKey: queryKeys.userSubscriptions(realmId, page),
    queryFn: async () => {
      const response = await listMySubscriptions({
        query: { page: page + 1, pageSize: DEFAULT_PAGE_SIZE },
      })
      if (response.error) throw response.error
      return response.data
    },
    retry: RETRY_COUNT,
    placeholderData: keepPreviousData,
  })

export async function getSubscriptionHistory(
  _realmId: string,
  subscriptionId: string
): Promise<SingleSubscriptionHistoryResponse> {
  const response = await getSubscriptionHistoryApi({
    path: { subscriptionId },
  })
  return handleApiResponse(response) as SingleSubscriptionHistoryResponse
}

export async function getGlobalSubscriptionHistory(
  _realmId: string,
  filters: HistoryFilters,
  page: number = 1,
  pageSize: number = 20
): Promise<GlobalSubscriptionHistoryResponse> {
  const response = await listSubscriptionHistory({
    query: {
      ...filters,
      page,
      pageSize,
    },
  })
  return handleApiResponse(response) as GlobalSubscriptionHistoryResponse
}

export const subscriptionHistoryQueryOptions = (realmId: string, subscriptionId: string) =>
  queryOptions({
    queryKey: queryKeys.subscriptionHistory(realmId, subscriptionId),
    queryFn: () => getSubscriptionHistory(realmId, subscriptionId),
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_5_MIN,
    gcTime: GC_TIME_5_MIN,
  })

export const globalSubscriptionHistoryQueryOptions = (
  realmId: string,
  filters: HistoryFilters,
  page: number = 1,
  pageSize: number = 20
) =>
  queryOptions({
    queryKey: queryKeys.globalSubscriptionHistory(realmId, filters, page, pageSize),
    queryFn: () => getGlobalSubscriptionHistory(realmId, filters, page, pageSize),
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_2_MIN,
    gcTime: GC_TIME_5_MIN,
    // Keep the previous page visible while a filter/pagination change refetches,
    // so the list doesn't blank out between Apply Filters and the new data.
    placeholderData: keepPreviousData,
  })

export const pointsWalletQueryOptions = (realmId: string, userId: string) =>
  queryOptions({
    queryKey: queryKeys.pointsWallet(realmId, userId),
    queryFn: async () =>
      handleApiResponse(await getWallet({ path: { userId } })) as PointsWalletResponse,
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_2_MIN,
  })

export const pointsTransactionsQueryOptions = (
  realmId: string,
  filters: {
    userId?: string
    clientAppId?: string
    subscriptionId?: string
    transactionType?: string
    bucketId?: string
    startTime?: string
    endTime?: string
    page?: number
    pageSize?: number
  }
) =>
  queryOptions({
    queryKey: queryKeys.pointsTransactions(realmId, filters),
    queryFn: async () => {
      const data = handleApiResponse(
        await listTransactions({
          query: {
            userId: filters.userId,
            clientAppId: filters.clientAppId,
            subscriptionId: filters.subscriptionId,
            transactionType: filters.transactionType,
            bucketId: filters.bucketId,
            startTime: filters.startTime,
            endTime: filters.endTime,
            page: filters.page,
            pageSize: filters.pageSize,
          },
        })
      )
      return {
        total: data.total,
        page: data.page,
        pageSize: data.pageSize,
        transactions: data.items,
      }
    },
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_2_MIN,
  })

export const userPointsTransactionsQueryOptions = (filters: {
  clientAppId?: string
  subscriptionId?: string
  transactionType?: TransactionType
  bucketId?: string
  startTime?: string
  endTime?: string
  page?: number
  pageSize?: number
}) =>
  queryOptions({
    queryKey: queryKeys.userPointsTransactions(filters),
    queryFn: async () => {
      const data = handleApiResponse(await listUserTransactions({ query: filters }))
      return {
        total: data.total,
        page: data.page,
        pageSize: data.pageSize,
        transactions: data.items,
      }
    },
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_2_MIN,
  })

export const userPointsWalletsQueryOptions = queryOptions({
  queryKey: queryKeys.userPointsWallets(),
  queryFn: async () => handleApiResponse(await listUserWallets()) as ListWalletsByBucketResponse,
  retry: RETRY_COUNT,
  staleTime: STALE_TIME_2_MIN,
})

export const registrationRulesQueryOptions = (realmId: string) =>
  queryOptions({
    queryKey: queryKeys.registrationRules(realmId),
    queryFn: async () => {
      try {
        const response = await getRegistrationRules({})
        if (response.error) handleApiErrorWithStatus(response.error)
        return response.data as RegistrationRulesResponse
      } catch (error) {
        handleApiErrorWithStatus(error)
      }
    },
    retry: clientErrorRetry,
    staleTime: STALE_TIME_5_MIN,
  })

export const updateRegistrationRulesMutation = async (
  _realmId: string,
  data: UpsertRegistrationRulesRequest
) => {
  try {
    const response = await upsertRegistrationRules({
      body: data,
    })
    if (response.error) handleApiErrorWithStatus(response.error)
    return response.data
  } catch (error) {
    handleApiErrorWithStatus(error)
  }
}

// A payment can settle on the checkout page or while tracking it in purchase history.
export function invalidatePurchaseCaches(queryClient: QueryClient, realmId: string) {
  void queryClient.invalidateQueries({ queryKey: queryKeys.purchaseHistory(realmId, {}) })
  void queryClient.invalidateQueries({ queryKey: queryKeys.walletsByBucket(realmId) })
  void queryClient.invalidateQueries({ queryKey: [QUERY_KEYS.USER_SUBSCRIPTIONS, realmId] })
  void queryClient.invalidateQueries({ queryKey: [QUERY_KEYS.PURCHASE_OPTIONS, realmId] })
  void queryClient.invalidateQueries({ queryKey: queryKeys.userFeatureAvailability() })
}

export const purchaseOptionsQueryOptions = (realmId: string, clientAppId: string) =>
  queryOptions({
    queryKey: queryKeys.purchaseOptions(realmId, clientAppId),
    queryFn: async () => {
      const response = await listPurchaseOptions({
        path: { clientAppId },
      })
      if (response.error) throw response.error
      return (
        (response.data as PurchaseOptionListResponse | undefined) ?? {
          items: [],
        }
      )
    },
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_2_MIN,
  })

export interface PurchaseHistoryFilters {
  page?: number
  pageSize?: number
  paymentProvider?: string
  startDate?: string
  endDate?: string
}

export const purchaseHistoryQueryOptions = (
  realmId: string,
  filters: PurchaseHistoryFilters = {}
) =>
  queryOptions({
    queryKey: queryKeys.purchaseHistory(realmId, filters as Record<string, unknown>),
    queryFn: async () => {
      const query: Record<string, unknown> = {}
      if (filters.page !== undefined) query.page = filters.page
      if (filters.pageSize !== undefined) query.page_size = filters.pageSize
      if (filters.paymentProvider !== undefined) query.payment_provider = filters.paymentProvider
      if (filters.startDate !== undefined) query.start_date = filters.startDate
      if (filters.endDate !== undefined) query.end_date = filters.endDate

      const response = await getPurchaseHistory({
        query: query as {
          page?: number | null
          page_size?: number | null
          payment_provider?: string | null
          start_date?: string | null
          end_date?: string | null
        },
      })
      if (response.error) throw response.error
      return response.data as PurchaseHistoryResponse
    },
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_2_MIN,
    placeholderData: keepPreviousData,
  })

export interface PaymentAttemptStatusOptions {
  /**
   * Poll interval while the attempt is Pending / RequiresAction. Pages that
   * show a live "check your first deduction" state pass a tighter interval.
   */
  pollIntervalMs?: number
}

export const paymentAttemptStatusQueryOptions = (
  realmId: string,
  attemptId: string,
  { pollIntervalMs = TIME_CONSTANTS.ONE_MINUTE }: PaymentAttemptStatusOptions = {}
) =>
  queryOptions({
    queryKey: queryKeys.paymentAttemptStatus(realmId, attemptId),
    queryFn: async () => {
      if (!attemptId) {
        throw new Error('attemptId is required')
      }
      const response = await getPaymentAttemptStatus({
        path: { attemptId },
      })
      if (response.error) throw response.error
      return response.data
    },
    retry: RETRY_COUNT,
    staleTime: TIME_CONSTANTS.ONE_MINUTE, // More frequent updates for payment status
    refetchInterval: (query) => {
      // Handle test environment where query might be undefined or a mock
      if (!query || !query.state) {
        return false
      }
      // Stop once the last fetch errored (e.g. attempt deleted server-side);
      // there is nothing to poll towards until a manual refetch succeeds.
      if (query.state.error) {
        return false
      }
      // Poll more frequently for pending payments
      const status = query.state.data as PaymentAttemptStatusResponse | undefined
      if (status && (status.status === 'Pending' || status.status === 'RequiresAction')) {
        return pollIntervalMs
      }
      return false
    },
  })

export const paymentProvidersQueryOptions = (realmId: string) =>
  queryOptions({
    queryKey: queryKeys.paymentProviders(realmId),
    queryFn: async () => {
      const response = await listPaymentProviders({})
      if (response.error) throw response.error
      return response.data?.providers ?? []
    },
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_5_MIN,
  })

export interface PaymentOrderFilters {
  page?: number
  search?: string
  provider?: string
  status?: string
  refunded?: boolean
}

export const paymentOrdersQueryOptions = (realmId: string, filters: PaymentOrderFilters = {}) =>
  queryOptions({
    queryKey: queryKeys.paymentOrders(realmId, filters as Record<string, unknown>),
    queryFn: async () => handleApiResponse(await listOrders({ query: filters })),
    retry: false,
  })

export const paymentOrderDetailQueryOptions = (realmId: string, orderId: string) =>
  queryOptions({
    queryKey: queryKeys.paymentOrder(realmId, orderId),
    queryFn: async () => handleApiResponse(await orderDetail({ path: { orderId } })),
    gcTime: 0,
    retry: false,
  })

export const auditListQueryOptions = (
  realmId: string,
  filters: {
    page?: number
    pageSize?: number
    category?: string
    action?: string
    actorId?: string
    startTime?: string
    endTime?: string
  }
) =>
  queryOptions({
    queryKey: queryKeys.audit(realmId, filters),
    queryFn: async () =>
      handleApiResponse(
        await listAuditEvents({
          query: {
            page: filters.page ?? 0,
            pageSize: filters.pageSize ?? 20,
            category: filters.category,
            action: filters.action,
            actorId: filters.actorId,
            startTime: filters.startTime,
            endTime: filters.endTime,
          },
        })
      ),
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_5_MIN,
  })

export const auditDetailQueryOptions = (realmId: string, eventId: string) =>
  queryOptions({
    queryKey: queryKeys.auditDetail(realmId, eventId),
    queryFn: async () => handleApiResponse(await getAuditEvent({ path: { eventId } })),
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_5_MIN,
  })

export const dashboardStatsQueryOptions = (realmId: string) =>
  queryOptions({
    queryKey: queryKeys.dashboardStats(realmId),
    queryFn: async () => {
      const response = await getDashboardStats({})
      if (response.error) throw response.error
      return response.data
    },
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_2_MIN,
  })

// The stats endpoints accept only 7 or 30 (days); anything else answers 400.
export type StatisticsWindow = 7 | 30

export const paymentStatsQueryOptions = (realmId: string, days: StatisticsWindow) =>
  queryOptions({
    queryKey: queryKeys.paymentStats(realmId, days),
    queryFn: async () => {
      const response = await getPaymentStats({ query: { days } })
      if (response.error) throw response.error
      return response.data
    },
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_2_MIN,
  })

export const pointsConsumptionStatsQueryOptions = (realmId: string, days: StatisticsWindow) =>
  queryOptions({
    queryKey: queryKeys.pointsConsumptionStats(realmId, days),
    queryFn: async () => {
      const response = await getPointsConsumptionStats({ query: { days } })
      if (response.error) throw response.error
      return response.data
    },
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_2_MIN,
  })

export const emailStatusQueryOptions = (realmId: string) =>
  queryOptions({
    queryKey: queryKeys.emailStatus(realmId),
    queryFn: async () => {
      const response = await emailStatus({})
      if (response.error) throw response.error
      return response.data
    },
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_2_MIN,
  })

// Requires the `settings.view` permission: the settings page's AccessDenied
// gate renders the panel — and fires this query — only after that check.
export const emailTemplatesQueryOptions = (realmId: string) =>
  queryOptions({
    queryKey: queryKeys.emailTemplates(realmId),
    queryFn: async () => {
      const response = await listEmailTemplates({})
      if (response.error) throw response.error
      return response.data
    },
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_2_MIN,
  })

export const apiKeysQueryOptions = (
  realmId: string,
  filters: {
    page?: number
    pageSize?: number
  }
) =>
  queryOptions({
    queryKey: queryKeys.apiKeys(realmId, filters),
    queryFn: async () =>
      handleApiResponse(
        await listApiKeys({
          query: {
            page: filters.page ?? 0,
            pageSize: filters.pageSize ?? 20,
          },
        })
      ),
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_5_MIN,
  })

export const apiKeyQueryOptions = (realmId: string, id: string) =>
  queryOptions({
    queryKey: queryKeys.apiKey(realmId, id),
    queryFn: async () => handleApiResponse(await getApiKey({ path: { apiKeyId: id } })),
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_5_MIN,
  })

export const webhooksQueryOptions = (
  realmId: string,
  filters: {
    page?: number
    pageSize?: number
  }
) =>
  queryOptions({
    queryKey: queryKeys.webhooks(realmId, filters),
    queryFn: async () =>
      handleApiResponse(
        await listWebhookSubscriptions({
          query: {
            page: filters.page ?? 0,
            pageSize: filters.pageSize ?? 20,
          },
        })
      ),
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_5_MIN,
  })

export const webhookQueryOptions = (realmId: string, subscriptionId: string) =>
  queryOptions({
    queryKey: queryKeys.webhook(realmId, subscriptionId),
    queryFn: async () =>
      handleApiResponse(await getWebhookSubscription({ path: { subscriptionId } })),
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_5_MIN,
  })

export const adminApiKeyRolesQueryOptions = (realmId: string, apiKeyId: string) =>
  queryOptions({
    queryKey: queryKeys.apiKeyRoles(realmId, apiKeyId),
    queryFn: async () =>
      handleApiResponse(
        await adminGetApiKeyRoles({
          path: { apiKeyId },
        })
      ),
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_5_MIN,
  })

export const updateApiKeyRolesMutation = async (
  _realmId: string,
  apiKeyId: string,
  roleIds: string[]
) => {
  try {
    const response = await adminUpdateApiKeyRoles({
      path: { apiKeyId },
      body: { roleIds },
    })
    if (response.error) handleApiErrorWithStatus(response.error)
    return response.data
  } catch (error) {
    handleApiErrorWithStatus(error)
  }
}

export interface EntitlementMappingFilters {
  paymentProvider?: string
  enabled?: boolean
  page?: number
  pageSize?: number
}

export const entitlementMappingsQueryOptions = (
  realmId: string,
  filters: EntitlementMappingFilters = {}
) =>
  queryOptions({
    queryKey: queryKeys.entitlementMappings(realmId, filters as Record<string, unknown>),
    queryFn: async () => {
      const query: Record<string, unknown> = {}
      if (filters.paymentProvider !== undefined) query.paymentProvider = filters.paymentProvider
      if (filters.enabled !== undefined) query.enabled = filters.enabled
      if (filters.page !== undefined) query.page = filters.page
      if (filters.pageSize !== undefined) query.pageSize = filters.pageSize

      // Product groups can straddle pages. Load the whole unfiltered catalog for the editor.
      const loadPage = async (params: Record<string, unknown>) => {
        const response = await client.get<ListEntitlementMappingsResponses>({
          url: '/api/bill/entitlement-mappings',
          query: params,
        })
        if (response.error) throw response.error
        if (!response.data) throw new Error('Missing product catalog response')
        return response.data
      }
      if (Object.keys(query).length) return loadPage(query)
      const pageSize = 100
      const first = await loadPage({ page: 1, pageSize })
      if (first.items.length >= first.total) return first
      const pageCount = Math.ceil(first.total / pageSize)
      // Pages 2..N are independent reads; fetch them concurrently and keep
      // the deterministic page order when stitching.
      const rest = await Promise.all(
        Array.from({ length: pageCount - 1 }, (_, i) => loadPage({ page: i + 2, pageSize }))
      )
      const items = [...first.items]
      for (const page of rest) items.push(...page.items)
      return { ...first, items }
    },
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_2_MIN,
  })

export const entitlementMappingQueryOptions = (realmId: string, mappingId: string) =>
  queryOptions({
    queryKey: queryKeys.entitlementMapping(realmId, mappingId),
    queryFn: async () => {
      const response = await getEntitlementMapping({
        path: { mappingId },
      })
      if (response.error) throw response.error
      return response.data as EntitlementMappingResponse
    },
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_2_MIN,
  })

export interface SubscriptionFilters {
  entitlementKey?: string
  status?: string
  paymentProvider?: string
  page?: number
  pageSize?: number
}

export const subscriptionsQueryOptions = (realmId: string, filters: SubscriptionFilters = {}) =>
  queryOptions({
    queryKey: queryKeys.subscriptions(realmId, filters as Record<string, unknown>),
    queryFn: async () => {
      const query: Record<string, unknown> = {}
      if (filters.entitlementKey !== undefined) query.entitlementKey = filters.entitlementKey
      if (filters.status !== undefined) query.status = filters.status
      if (filters.paymentProvider !== undefined) query.paymentProvider = filters.paymentProvider
      if (filters.page !== undefined) query.page = filters.page
      if (filters.pageSize !== undefined) query.pageSize = filters.pageSize

      const response = await client.get<SubscriptionListResponse>({
        url: `/api/bill/subscriptions`,
        query,
      })
      if (response.error) throw response.error
      return response.data
    },
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_2_MIN,
    // Keep the previous page visible while a filter/pagination change refetches,
    // so the table doesn't blank out into the loading skeleton each time.
    placeholderData: keepPreviousData,
  })

export const subscriptionDetailQueryOptions = (realmId: string, subscriptionId: string) =>
  queryOptions({
    queryKey: queryKeys.adminSubscription(realmId, subscriptionId),
    queryFn: async () => {
      const response = await getSubscription({
        path: { subscriptionId },
      })
      if (response.error) throw response.error
      return response.data as SubscriptionDetailResponse
    },
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_2_MIN,
  })

export const creditBucketsListQueryOptions = (realmId: string) =>
  queryOptions({
    queryKey: queryKeys.creditBucketsList(realmId),
    queryFn: async () => handleApiResponse(await listCreditBucketsHandler({})) as BucketResponse[],
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_2_MIN,
  })

export const creditBucketDetailQueryOptions = (realmId: string, bucketId: string) =>
  queryOptions({
    queryKey: queryKeys.creditBucket(realmId, bucketId),
    queryFn: async () =>
      handleApiResponse(
        await getCreditBucketHandler({ path: { bucketId } })
      ) as BucketDetailResponse,
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_2_MIN,
  })

export const creditBucketOverviewQueryOptions = (realmId: string) =>
  queryOptions({
    queryKey: queryKeys.creditBucketOverview(realmId),
    queryFn: async () =>
      handleApiResponse(await getBucketOverviewHandler({})) as BucketOverviewResponse,
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_2_MIN,
  })

/**
 * Wallets grouped by (bucket_id, user_id) for a realm — `GET /api/points/wallets`
 * via the generated `listWallets` SDK (returns `ListWalletsByBucketResponse`).
 *
 * Backend scoping (Gap #2 fix): the endpoint is `points.view`-gated, and the service
 * hard-scopes the result to the caller's identity.
 *   - `points.view`-only callers receive ONLY their own wallet rows (server-injected
 *     `user_id`; the client cannot target another user — `search` is stripped
 *     server-side for non-managers).
 *   - `points.manage` holders receive the full realm-wide (cross-user) set.
 *   - the user points page still client-filters `items` by the current `userId`
 *     via `deriveUserPointsView` — now a defensive no-op for view-only callers, kept
 *     because it is harmless and still correct.
 *   - admin wallets consumes the full `items` + `crossBucketTotal`.
 *
 * For a `points.view`-only caller `crossBucketTotal` is that user's own cross-bucket
 * total; for a `points.manage` caller it is the realm-wide cross-user total.
 */
export const walletsByBucketQueryOptions = (realmId: string) =>
  queryOptions({
    queryKey: queryKeys.walletsByBucket(realmId),
    queryFn: async () => handleApiResponse(await listWallets({})) as ListWalletsByBucketResponse,
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_2_MIN,
  })

/**
 * Convert agreement summaries (snake_case wire shape) into the camelCase
 * `{ agreementType, versionId }` pairs expected by login/TOTP retry requests.
 */
export function toAuthConsentAgreements(
  agreements: LegalAgreementSummary[]
): Array<{ agreementType: string; versionId: string }> {
  return agreements.map((agreement) => ({
    agreementType: agreement.agreement_type,
    versionId: agreement.version_id,
  }))
}

/**
 * Convert agreement summaries into the snake_case `RecordConsentRequest` body
 * used by `POST /api/user/consent`.
 */
export function toRecordConsentRequest(agreements: LegalAgreementSummary[]): RecordConsentRequest {
  return {
    agreements: agreements.map((agreement) => ({
      agreement_type: agreement.agreement_type,
      version_id: agreement.version_id,
    })),
  }
}

/**
 * Build a `RecordConsentRequest` from the current `ConsentStatusItem` rows.
 * Posts the realm's current effective version ids for every pending item.
 */
export function toRecordConsentRequestFromStatus(items: ConsentStatusItem[]): RecordConsentRequest {
  return {
    agreements: items.map((item) => ({
      agreement_type: item.agreement_type,
      version_id: item.current_version_id,
    })),
  }
}

export const legalAgreementsQueryOptions = (realmId: string) =>
  queryOptions({
    queryKey: queryKeys.legalAgreements(realmId),
    queryFn: async () => handleApiResponse(await listAgreements({ path: { realmId } })),
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_5_MIN,
  })

export const legalAgreementQueryOptions = (
  realmId: string,
  agreementType: string,
  locale?: string
) =>
  queryOptions({
    queryKey: queryKeys.legalAgreement(realmId, agreementType, locale),
    queryFn: async () => {
      const request = locale
        ? { path: { realmId, agreementType }, query: { locale } }
        : { path: { realmId, agreementType } }
      return handleApiResponse(await getAgreement(request))
    },
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_5_MIN,
  })

export const consentStatusQueryOptions = (realmId: string) =>
  queryOptions({
    queryKey: queryKeys.consentStatus(realmId),
    queryFn: async () => handleApiResponse(await getConsentStatus({})),
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_2_MIN,
    gcTime: GC_TIME_5_MIN,
  })

export const legalAdminAgreementsQueryOptions = (realmId: string) =>
  queryOptions({
    queryKey: queryKeys.legalAdminAgreements(realmId),
    queryFn: async () => handleApiResponse(await adminListAgreements({})),
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_2_MIN,
  })

// Legal consent switch: the backend read defaults to enabled when no row
// exists (fail-open).
export const legalSettingsQueryOptions = (realmId: string) =>
  queryOptions({
    queryKey: queryKeys.legalSettings(realmId),
    queryFn: async () => handleApiResponse(await adminGetLegalSettings({})),
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_2_MIN,
  })

export const updateLegalSettingsMutation = async (_realmId: string, enabled: boolean) => {
  const response = await adminUpdateLegalSettings({ body: { enabled } })
  if (response.error) throw response.error
  return response.data
}

/// Past-version detail for the admin "view version" dialog. Lazily fetched on
/// demand (the history list only carries summaries; the full body is pulled
/// when an admin opens a specific version). Callers pass `enabled` to gate the
/// fetch until a version is selected.
export const legalVersionQueryOptions = (realmId: string, versionId: string) =>
  queryOptions({
    queryKey: queryKeys.legalVersion(realmId, versionId),
    queryFn: async () => handleApiResponse(await adminGetVersion({ path: { versionId } })),
    retry: RETRY_COUNT,
    staleTime: STALE_TIME_5_MIN,
  })

export const recordConsentMutation = async (
  _realmId: string,
  data: RecordConsentRequest
): Promise<void> => {
  const response = await recordConsent({ body: data })
  if (response.error) throw response.error
}

export const deleteAccountMutation = async (password: string): Promise<void> => {
  // High-risk op (delete_account): obtain a single-use reauth ticket using the
  // user's password, then submit account deletion with it.
  const reauthToken = await obtainReauthToken('delete_account', password)
  const response = await deleteAccount({ body: { reauthToken } })
  if (response.error) throw response.error
}

export const publishCustomAgreementMutation = async (
  _realmId: string,
  agreementType: string,
  data: PublishCustomRequest
): Promise<PublishVersionResponse> => {
  const response = await adminPublishCustom({
    path: { agreementType },
    body: data,
  })
  if (response.error) throw response.error
  return response.data as PublishVersionResponse
}

export const revertToDefaultAgreementMutation = async (
  _realmId: string,
  agreementType: string
): Promise<PublishVersionResponse> => {
  const response = await adminRevertToDefault({ path: { agreementType } })
  if (response.error) throw response.error
  return response.data as PublishVersionResponse
}

/// Draft query: returns the staged draft, or `null` when none exists (a 404
/// from the backend — "no draft saved for this type" — is treated as the
/// normal "no draft yet" state, not an error).
///
/// The 404 is folded to `null` inside `queryFn`, so it never reaches `retry`.
/// Transient errors (500, network) should still get the standard one-shot retry
/// — a flake must not present as "no draft" and silently blank the admin form.
export const legalDraftQueryOptions = (realmId: string, agreementType: string) =>
  queryOptions({
    queryKey: queryKeys.legalDraft(realmId, agreementType),
    queryFn: async () => {
      const response = await adminGetDraft({ path: { agreementType } })
      // A 404 ("no draft saved for this type") is the normal "no draft yet"
      // state, not an error. Inspect the raw response error's status before
      // `handleApiResponse` would wrap it as a plain Error (which loses the
      // status code). Any other error is surfaced normally.
      const err = response.error as { status?: number } | undefined
      if (err?.status === 404) return null
      return handleApiResponse(response) as LegalAgreementDraftResponse
    },
    retry: clientErrorRetry,
    staleTime: STALE_TIME_2_MIN,
  })

export const saveDraftMutation = async (
  _realmId: string,
  agreementType: string,
  data: SaveDraftRequest
): Promise<LegalAgreementDraftResponse> => {
  const response = await adminSaveDraft({ path: { agreementType }, body: data })
  if (response.error) throw response.error
  return response.data as LegalAgreementDraftResponse
}

export const discardDraftMutation = async (
  _realmId: string,
  agreementType: string
): Promise<void> => {
  const response = await adminDiscardDraft({ path: { agreementType } })
  if (response.error) throw response.error
}

/// Publish the staged draft. `versionLabelOverride` optionally replaces the
/// draft's label for this publish only; when omitted the draft's stored label
/// is used. Returns the newly published version identifiers.
export const publishFromDraftMutation = async (
  _realmId: string,
  agreementType: string,
  versionLabelOverride?: string | null
): Promise<PublishVersionResponse> => {
  const body = versionLabelOverride !== undefined ? { version_label: versionLabelOverride } : {}
  const response = await adminPublishFromDraft({ path: { agreementType }, body })
  if (response.error) throw response.error
  return response.data as PublishVersionResponse
}
export const userPortalAppsQueryOptions = (realmId: string) =>
  queryOptions({
    queryKey: [...queryKeys.eic(realmId), 'portal'],
    queryFn: async () => handleApiResponse(await listPortalApps()),
    retry: false,
    staleTime: 0,
  })
