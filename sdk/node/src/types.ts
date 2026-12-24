/**
 * Wire types for the Herald external API (`/api/ext/*`), ported 1:1 from the
 * Rust `herald-sdk` crate (source of truth): fields the backend always emits
 * as `null` are `| null`; fields it omits when absent are `?`.
 */

/** Wire unions mirror the backend domain enums (serde snake_case, see api.json). */
export type UserStatus = 'wait_verified' | 'normal' | 'forbidden' | 'deleted'

export type SubscriptionStatus =
  | 'active'
  | 'canceled'
  | 'expired'
  | 'incomplete'
  | 'paused'
  | 'trialing'
  | 'past_due'
  | 'scheduled_cancel'
  | 'dispute'
  | 'pending'

export interface Rule {
  resource: string
  action: string
}

/** `POST /api/ext/permission/check` request. */
export interface PermissionCheckRequest {
  /** Browser access token issued by `/api/auth/{realmId}/login`. */
  accessToken: string
  /** Required by the backend: a missing/empty `rules` array is a 400
   * `rules_required`; at most 50 rules per request (400 `rules_too_many`). */
  rules: Rule[]
}

export interface PermissionCheckResponse {
  allowed: boolean
  userId?: string
  /** Why Herald refused to answer the check. Absent on an allow and on a
   * plain rule denial (`allowed: false` without `error` = authenticated but
   * not permitted). `token_not_found`/`invalid_token` → treat as 401;
   * `cross_realm_access_forbidden`/`forbidden` → 403. */
  error?: string
}

export interface UserSubscriptionPage {
  items: Pick<SubscriptionDetail, 'id' | 'status' | 'entitlementKey' | 'paymentProvider'>[]
  total: number
}

export interface SubscriptionDetail {
  id: string
  status: SubscriptionStatus
  entitlementKey: string
  paymentProvider: string
  /** Provider price id bound to this subscription; omitted for price-less
   * providers (Creem) or when the subscription has no bound price yet. */
  externalPriceId?: string
  currentPeriodStart: string | null
  currentPeriodEnd: string | null
  cancelAt: string | null
  cancelAtPeriodEnd: boolean | null
  createdAt: string
  updatedAt: string
}

export interface PointsBalanceResponse {
  userId: string
  balance: number
  /** Balance per credit pool; `balance` is their total. Optional: servers
   * predating these fields omit them (Rust `#[serde(default)]`). */
  topupBalance?: number
  subscriptionBalance?: number
  grantedBalance?: number
  registrationBalance?: number
  freePeriodicBalance?: number
  totalPaidGranted?: number
  totalRecharged: number
  totalConsumed: number
  unit: string
  /** Mirrors `unit`; optional for the same pre-legacy-server reason as the per-pool fields. */
  currency?: string
  updatedAt: string
  /** Earliest upcoming pool expiry (RFC3339) within this balance's scope;
   * `null` when no pool balance expires; omitted by servers that predate it. */
  expiresAt?: string | null
}

/** Per-bucket transaction inside a multi-bucket consume response.
 * Single-pool consume → `transactions` has length 1; `amount` is the deduction magnitude (positive). */
export interface BucketTransaction {
  transactionId: string
  bucketId: string
  walletId: string
  userId: string
  amount: number
  balanceAfter: number
}

/** Ledger-level allocation detail for a consume. */
export interface AllocationDetail {
  bucketId: string
  walletId: string
  ledgerId: string
  creditType: string
  allocatedAmount: number
}

/** Points consume response (per-bucket multi-transaction shape). */
export interface ConsumePointsResponse {
  userId: string
  amount: number
  correlationId: string
  transactions: BucketTransaction[]
  allocations: AllocationDetail[]
}

/** Points grant response. */
export interface GrantPointsResponse {
  transactionId: string
  userId: string
  bucketId: string
  amount: number
  grantedBalance: number
  balance: number
  expiresAt?: string
}

/** Points transaction detail. Absent optionals are serialized by the backend
 * as `null` (not omitted), hence `| null` rather than `?`. */
export interface TransactionDetail {
  transactionId: string
  walletId: string
  userId: string
  transactionType: string
  amount: number
  balanceAfter: number
  description: string | null
  clientAppId: string | null
  subscriptionId: string | null
  externalRefId: string | null
  createdAt: string
}

/** Per-credit-type balances (`balancesByType`). */
export interface BalancesByType {
  topup?: number
  subscription?: number
  registration?: number
  freePeriodic?: number
  granted?: number
}

/** Quota window read view (`QuotaWindowView`): one row per distinct window
 * `key` for a (user, bucket). `key` is a stable display identity derived from
 * the window length (e.g. `5h`/`week`), NOT a row ordinal; `isTightest` flags
 * the minimum-remaining (spendable-from-quota) window. */
export interface QuotaWindowView {
  /** Stable display key (config-derived, not row ordinal). */
  key: string
  limit: number
  used: number
  remaining: number
  /** Sliding window length in seconds (month ≈ 30d). */
  windowSeconds: number
  /** Approximate next reset point of the window (ISO8601); omitted when no
   * consume has occurred in the window yet. */
  resetsAt?: string
  /** True if this window is the minimum-remaining (tightest) constraint. */
  isTightest: boolean
  /** True if `remaining == 0`. */
  exhausted: boolean
}

/** Wallet balances grouped by Credit Bucket (`WalletByBucket`): for the
 * admin view `userId` is populated and rows group per `(user, bucket)`;
 * for the `users/me/points/wallets` view `userId` is the calling user. */
export interface WalletByBucket {
  bucketId?: string | null
  name?: string | null
  enabled?: boolean | null
  userId: string
  balancesByType: BalancesByType
  /** Currently spendable total for this bucket = window-available
   * (`spendableFromQuota`) + pool balance (`spendableFromPool`). */
  bucketTotal: number
  /** Per-window quota view for this (user, bucket); omitted for a pool-only
   * bucket (no active subscription / free-periodic quota entitlement). */
  quotaWindows?: QuotaWindowView[]
  /** Window-quota available amount = minimum `remaining` across
   * `quotaWindows` (the tightest constraint); omitted for pool-only buckets. */
  spendableFromQuota?: number
  /** Pool-side balance sum (topup + registration + granted credit types) for
   * this bucket; omitted for window-only buckets with no pool balance. */
  spendableFromPool?: number
}

export interface AdminUserSdkInput {
  email: string
  password: string
}

export interface CreateRealmSdkRequest {
  name: string
  description?: string | null
  adminUser: AdminUserSdkInput
}

export interface AdminUserSdkOutput {
  id: string
  email: string
  role: string
}

export interface RealmInfo {
  id: string
  name: string
  description: string | null
  adminUser: AdminUserSdkOutput | null
  createdAt: string
  updatedAt: string
}

export interface RealmItem {
  id: string
  name: string
  description: string | null
  createdAt: string
  updatedAt: string
}

export interface CreateUserSdkRequest {
  email: string
  password: string
  nickname?: string | null
}

export interface UserInfo {
  id: string
  email: string
  nickname: string | null
  status: UserStatus
  createdAt: string
}

export interface UserPage {
  items: UserInfo[]
  /** 1-based page number echo. */
  page: number
  pageSize: number
  /** Total matching users across all pages. */
  total: number
}

/** Attribute value type as declared by the realm (`valueType` on the wire). */
export type UserAttributeValueType = 'string' | 'integer' | 'decimal'

export interface UserAttributeEntry {
  name: string
  displayName: string
  valueType: UserAttributeValueType
  /** Required means writes must not leave this attribute empty; the
   * server rejects clearing it. */
  required: boolean
  /** `null` = unconstrained. */
  maxLength: number | null
  /** `null` = unconstrained. */
  enumOptions: string[] | null
  /** `null` = unconstrained. */
  regex: string | null
  multiValue: boolean
  selfEditable: boolean
  /** Metadata only: this permission-granted surface returns every
   * declared attribute regardless of the flag. */
  thirdPartyVisible: boolean
  /** The user's current values; empty array = unset. */
  values: string[]
}

export interface UserAttributes {
  /** Every active declaration of the realm, in creation order. */
  attributes: UserAttributeEntry[]
}

/** Value for one key of the merge write: string for single-valued,
 * string[] for multi-valued, null (or []) clears the values. */
export type UserAttributeValue = string | string[] | null

export interface SetUserAttributesRequest {
  /** Each provided key replaces that attribute's values (null/[] clears),
   * omitted keys stay untouched, all-or-nothing on the server. */
  attributes: Record<string, UserAttributeValue>
}

export interface CreateClientAppSdkRequest {
  name: string
  description?: string | null
  redirectUris: string[]
}

export interface ClientAppInfo {
  id: string
  clientId: string
  clientSecret: string | null
  name: string
  description: string | null
  redirectUris: string[]
  enabled: boolean
  createdAt: string
}

export interface ClientAppItem {
  id: string
  clientId: string
  name: string
  enabled: boolean
  createdAt: string
}

export interface CreateOrgSdkRequest {
  /** App-side identifier (workspace id etc.); unique per Client App.
   * Replaying an existing externalId returns it with `created = false`. */
  externalId: string
  name?: string | null
  ownerId: string
}

export interface OrgInfo {
  id: string
  externalId: string
  name: string | null
  ownerId: string
  realmId: string
  clientId: string
  createdAt: string
  created: boolean
}

export interface OrgRoleRef {
  id: string
  name: string
}

export interface UpsertOrgMemberSdkRequest {
  userId: string
  /** Tier name within `(realm, org's clientId)`: built-ins `org-owner` /
   * `org-admin` / `org-member` or an app-defined tier. */
  role: string
  /** When set, the change passes that user's in-org management and self-hold
   * authority instead of the application's full rights. */
  actorUserId?: string | null
}

export interface OrgMemberInfo {
  orgId: string
  userId: string
  role: OrgRoleRef
  isOwner: boolean
  createdAt: string
  updatedAt: string
}

export interface OrgCheckRule {
  resource: string
  action: string
}

export interface OrgPermissionCheckSdkRequest {
  userId: string
  /** Every rule must hit for `allowed = true`. */
  rules: OrgCheckRule[]
}

/** Organization permission check result (denials are structured 200 bodies).
 * `role` is omitted by the backend when `member === false`. */
export interface OrgPermissionCheckResult {
  /** false = the user is not a member (distinct from a denied member). */
  member: boolean
  allowed: boolean
  role?: OrgRoleRef
}

export interface OrgMemberListItem {
  userId: string
  email: string
  nickname: string | null
  role: OrgRoleRef
  isOwner: boolean
  joinedAt: string
}

export interface OrgMemberPage {
  items: OrgMemberListItem[]
  page: number
  pageSize: number
  total: number
}

/** Single-member tier query result.
 * Optional fields are omitted by the backend when `member === false`. */
export interface OrgMemberLookup {
  member: boolean
  userId: string
  role?: OrgRoleRef
  isOwner?: boolean
  joinedAt?: string
}

export interface UserOrgListItem {
  orgId: string
  externalId: string
  name: string | null
  role: OrgRoleRef
  isOwner: boolean
  joinedAt: string
}

export interface UserOrgPage {
  items: UserOrgListItem[]
  page: number
  pageSize: number
  total: number
}
