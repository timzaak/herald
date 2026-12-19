/**
 * Wire types for the Herald external API (`/api/ext/*`).
 *
 * Ported 1:1 from the Rust `herald-sdk` crate (`sdk/rust/src/lib.rs`), which
 * is the source of truth for this SDK: field names follow the backend's
 * camelCase JSON contract, optionality mirrors the Rust `Option` fields (fields
 * the backend always emits as `null` are typed `| null`; fields the backend
 * omits when absent are optional `?`).
 */

/**
 * Wire unions mirroring the backend domain enums (serde snake_case names as
 * emitted by the Herald API — see api.json).
 */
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
   * plain rule denial: `allowed: false` without `error` means the user is
   * authenticated but not permitted.
   *
   * Values: `token_not_found` / `invalid_token` (treat as 401),
   * `cross_realm_access_forbidden` / `forbidden` (this key may not check the
   * token, treat as 403), `internal_error` (Herald could not answer). */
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
  /** Balance per credit pool; `balance` is their total. Optional — mirrors
   * the Rust crate's `#[serde(default)]`: servers that predate these fields
   * omit them, and this SDK does no runtime validation. */
  topupBalance?: number
  subscriptionBalance?: number
  grantedBalance?: number
  registrationBalance?: number
  freePeriodicBalance?: number
  totalPaidGranted?: number
  totalRecharged: number
  totalConsumed: number
  unit: string
  /** Mirrors `unit` on today's backend (both carry the point unit); optional
   * for the same pre-legacy-server reason as the per-pool fields. */
  currency?: string
  updatedAt: string
  /** Earliest upcoming pool expiry (RFC3339) within this balance's scope;
   * `null` when no pool balance expires; omitted by servers that predate it. */
  expiresAt?: string | null
}

/** Per-bucket transaction inside a multi-bucket consume response.
 *
 * Single-pool consume → `transactions` has length 1 (structure unified with
 * the multi-bucket case). `amount` is the deduction magnitude (positive). */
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

/** Points transaction detail (single-transaction query).
 *
 * Absent optionals are serialized by the backend as `null` (not omitted),
 * hence `| null` rather than `?`. */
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

/** Quota window read view (`QuotaWindowView`).
 *
 * One row per distinct window `key` for a (user, bucket). `key` is the stable
 * display identity derived from the window length (e.g. `5h`/`week`/`month`),
 * NOT a row ordinal. `isTightest` flags the minimum-remaining window (the
 * spendable-from-quota constraint); `exhausted` flags `remaining == 0`.
 * `resetsAt` is an ISO8601 string (matches the SDK's string-date convention). */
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

/** Wallet balances grouped by Credit Bucket (`WalletByBucket`).
 *
 * For the admin (`billing/points/wallets`) view, `userId` is populated and
 * rows group per `(user, bucket)`; for the `users/me/points/wallets` view,
 * `userId` is the calling user. */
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

/** Request body for creating a realm. */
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

/** Realm detail (create/get response). */
export interface RealmInfo {
  id: string
  name: string
  description: string | null
  adminUser: AdminUserSdkOutput | null
  createdAt: string
  updatedAt: string
}

/** Realm list item. */
export interface RealmItem {
  id: string
  name: string
  description: string | null
  createdAt: string
  updatedAt: string
}

/** Request body for creating a user. */
export interface CreateUserSdkRequest {
  email: string
  password: string
  nickname?: string | null
}

/** User info (create/get/list response). */
export interface UserInfo {
  id: string
  email: string
  nickname: string | null
  status: UserStatus
  createdAt: string
}

/** One page of the paginated user list (`listUsersPage`). */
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

/** One declared attribute of the realm with the target user's values
 * (wire `UserAttributeEntry`). */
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

/** Response of getUserAttributes / setUserAttributes. */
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

/** Request body for creating a client app. */
export interface CreateClientAppSdkRequest {
  name: string
  description?: string | null
  redirectUris: string[]
}

/** Client app detail (create/get response). */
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

/** Client app list item. */
export interface ClientAppItem {
  id: string
  clientId: string
  name: string
  enabled: boolean
  createdAt: string
}

/** Request body for creating an organization (`POST /api/ext/realms/{realmId}/orgs`). */
export interface CreateOrgSdkRequest {
  /** App-side identifier (workspace id etc.); unique per Client App.
   * Replaying an existing externalId returns it with `created = false`. */
  externalId: string
  name?: string | null
  ownerId: string
}

/** Organization detail (create response). */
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

/** Tier reference (id + name) of an organization role. */
export interface OrgRoleRef {
  id: string
  name: string
}

/** Request body for member upsert (add or change tier). */
export interface UpsertOrgMemberSdkRequest {
  userId: string
  /** Tier name within `(realm, org's clientId)`: built-ins `org-owner` /
   * `org-admin` / `org-member` or an app-defined tier. */
  role: string
  /** When set, the change passes that user's in-org management and self-hold
   * authority instead of the application's full rights. */
  actorUserId?: string | null
}

/** Membership view (upsert response). */
export interface OrgMemberInfo {
  orgId: string
  userId: string
  role: OrgRoleRef
  isOwner: boolean
  createdAt: string
  updatedAt: string
}

/** One rule of an organization permission check. */
export interface OrgCheckRule {
  resource: string
  action: string
}

/** Request body for the organization permission check. */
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

/** Member row of an organization member list. */
export interface OrgMemberListItem {
  userId: string
  email: string
  nickname: string | null
  role: OrgRoleRef
  isOwner: boolean
  joinedAt: string
}

/** Paginated organization member list. */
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

/** Row of a user's organization list. */
export interface UserOrgListItem {
  orgId: string
  externalId: string
  name: string | null
  role: OrgRoleRef
  isOwner: boolean
  joinedAt: string
}

/** Paginated user-organization list. */
export interface UserOrgPage {
  items: UserOrgListItem[]
  page: number
  pageSize: number
  total: number
}
