/**
 * Herald official Node.js SDK (server-side): API-key client for the external
 * API. Node 18+, zero runtime deps. For browsers use `herald-auth-web`.
 */

export { HeraldClient } from './client'

export { HeraldSdkError } from './errors'
export type { HeraldSdkErrorCode } from './errors'

export type {
  AdminUserSdkInput,
  AdminUserSdkOutput,
  AllocationDetail,
  BalancesByType,
  BucketTransaction,
  ClientAppInfo,
  ClientAppItem,
  ConsumePointsResponse,
  CreateClientAppSdkRequest,
  CreateOrgSdkRequest,
  CreateRealmSdkRequest,
  CreateUserSdkRequest,
  GrantPointsResponse,
  OrgCheckRule,
  OrgInfo,
  OrgMemberInfo,
  OrgMemberListItem,
  OrgMemberLookup,
  OrgMemberPage,
  OrgPermissionCheckResult,
  OrgPermissionCheckSdkRequest,
  OrgRoleRef,
  PermissionCheckRequest,
  PermissionCheckResponse,
  PointsBalanceResponse,
  QuotaWindowView,
  RealmInfo,
  RealmItem,
  Rule,
  SubscriptionDetail,
  UserSubscriptionPage,
  SubscriptionStatus,
  TransactionDetail,
  UpsertOrgMemberSdkRequest,
  UserInfo,
  UserAttributes,
  UserAttributeEntry,
  UserAttributeValueType,
  UserAttributeValue,
  UserOrgListItem,
  UserOrgPage,
  UserPage,
  SetUserAttributesRequest,
  UserStatus,
  WalletByBucket,
} from './types'

export {
  HeraldWebhookError,
  WEBHOOK_HEADER_DELIVERY_ID,
  WEBHOOK_HEADER_EVENT_ID,
  WEBHOOK_HEADER_EVENT_TYPE,
  WEBHOOK_HEADER_SIGNATURE,
  WEBHOOK_HEADER_TIMESTAMP,
  verifyAndParseWebhookEvent,
  verifyWebhookSignature,
} from './webhooks'
export type {
  HeraldWebhookEnvelope,
  HeraldWebhookErrorCode,
  HeraldWebhookEvent,
  RoleWebhookEventData,
  SubscriptionWebhookEventData,
  UserWebhookEventData,
  VerifyWebhookSignatureOptions,
  WebhookEventCategory,
  WebhookHeadersInput,
  WebhookRoleEventSource,
} from './webhooks'
