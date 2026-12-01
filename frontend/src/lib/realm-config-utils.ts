import type {
  RealmConfigResponse,
  UpdateWhiteLabelConfigRequest,
  UpdateCustomDomainConfigRequest,
  UpsertRealmConfigRequest,
} from '@/lib/api-generated'
import {
  whiteLabelConfigSchema,
  customDomainConfigSchema,
  type TOTPConfigForm,
  type RegistrationConfigForm,
  type PlatformSignupConfigForm,
  type WelcomeEmailConfigForm,
  type EmailConfigForm,
  type SmsConfigForm,
  type WhiteLabelConfigForm,
  type WhiteLabelBackgroundForm,
  type CustomDomainConfigForm,
  type LdapConfigForm,
  type LdapConfigState,
} from '@/lib/schemas/realm-config'

/**
 * Parses TOTP configuration from realm config array
 * Converts backend snake_case fields to frontend camelCase
 */
export function parseTOTPConfig(configs: RealmConfigResponse[]): TOTPConfigForm {
  const totpSettings = configs.find((c) => c.configType === 'totp' && c.configKey === 'settings')

  if (!totpSettings) {
    return {
      enabled: false,
      forceEnabled: false,
    }
  }

  try {
    const parsed = JSON.parse(totpSettings.configValue ?? '{}')
    return {
      enabled: parsed.enabled ?? false,
      forceEnabled: parsed.force_enabled ?? false,
    }
  } catch (error) {
    console.error('Failed to parse TOTP config:', error)
    return {
      enabled: false,
      forceEnabled: false,
    }
  }
}

/**
 * Parses Registration configuration from realm config array
 */
export function parseRegistrationConfig(configs: RealmConfigResponse[]): RegistrationConfigForm {
  const enabledConfig = configs.find(
    (c) => c.configType === 'registration' && c.configKey === 'enabled'
  )
  const requireEmailConfig = configs.find(
    (c) => c.configType === 'registration' && c.configKey === 'require_email_verification'
  )

  return {
    enabled: enabledConfig?.configValue === 'true',
    requireEmailVerification: requireEmailConfig?.configValue === 'true',
  }
}

/**
 * Parses Platform self-service signup configuration from realm config array.
 * Admin-realm-only single-row switch (DEC-009/013); missing row → false
 * (fail-closed), matching the public status endpoint's behavior.
 */
export function parsePlatformSignupConfig(
  configs: RealmConfigResponse[]
): PlatformSignupConfigForm {
  const enabledConfig = configs.find(
    (c) => c.configType === 'platform_signup' && c.configKey === 'enabled'
  )
  return {
    enabled: enabledConfig?.configValue === 'true',
  }
}

/** US-WE-002: a missing row reads as false (fail-closed). */
export function parseWelcomeEmailConfig(configs: RealmConfigResponse[]): WelcomeEmailConfigForm {
  const enabledConfig = configs.find(
    (c) => c.configType === 'welcome_email' && c.configKey === 'enabled'
  )
  return {
    enabled: enabledConfig?.configValue === 'true',
  }
}

/**
 * Builds TOTP config request for upsert operation
 * Converts frontend camelCase to backend snake_case
 */
export function buildTOTPConfigRequest(config: TOTPConfigForm) {
  return {
    configType: 'totp' as const,
    configKey: 'settings',
    configValue: JSON.stringify({
      enabled: config.enabled,
      force_enabled: config.forceEnabled,
    }),
    isSecret: false,
    enabled: config.enabled,
  }
}

/**
 * Builds Registration config request for upsert operation
 */
export function buildRegistrationConfigRequest(config: RegistrationConfigForm) {
  return [
    {
      configType: 'registration' as const,
      configKey: 'enabled',
      configValue: config.enabled ? 'true' : 'false',
      isSecret: false,
      enabled: true,
    },
    {
      configType: 'registration' as const,
      configKey: 'require_email_verification',
      configValue: config.requireEmailVerification ? 'true' : 'false',
      isSecret: false,
      enabled: true,
    },
  ]
}

/**
 * Builds Platform self-service signup config request for upsert operation.
 * Single row: configType=platform_signup, configKey=enabled (DEC-013).
 */
export function buildPlatformSignupConfigRequest(config: PlatformSignupConfigForm) {
  return [
    {
      configType: 'platform_signup' as const,
      configKey: 'enabled',
      configValue: config.enabled ? 'true' : 'false',
      isSecret: false,
      enabled: true,
    },
  ]
}

export function buildWelcomeEmailConfigRequest(config: WelcomeEmailConfigForm) {
  return [
    {
      configType: 'welcome_email' as const,
      configKey: 'enabled',
      configValue: config.enabled ? 'true' : 'false',
      isSecret: false,
      enabled: true,
    },
  ]
}

/** Masked placeholder returned by backend for secret fields */
const MASKED_SECRET = '••••••••'

/**
 * Parses Email configuration from realm config array
 */
export function parseEmailConfig(configs: RealmConfigResponse[]): EmailConfigForm {
  const emailConfigs = configs.filter((c) => c.configType === 'email')

  const find = (key: string) => emailConfigs.find((c) => c.configKey === key)

  return {
    provider: (find('provider')?.configValue as 'resend' | 'smtp') || 'resend',
    fromAddress: find('from_address')?.configValue ?? '',
    resendApiKey: find('resend_api_key')?.configValue ?? undefined,
    smtpHost: find('smtp_host')?.configValue ?? undefined,
    smtpPort: find('smtp_port')?.configValue ?? '587',
    smtpUsername: find('smtp_username')?.configValue ?? undefined,
    smtpPassword: find('smtp_password')?.configValue ?? undefined,
    smtpEncryption: (find('smtp_encryption')?.configValue as 'starttls' | 'ssl') ?? 'starttls',
  }
}

/**
 * Builds Email config request for upsert operation.
 * Secret fields (resendApiKey, smtpPassword) are only included when the user
 * has changed them (i.e. the value differs from the masked placeholder).
 */
export function buildEmailConfigRequest(config: EmailConfigForm) {
  const entries: {
    configKey: string
    configValue: string
    isSecret: boolean
  }[] = [
    { configKey: 'provider', configValue: config.provider, isSecret: false },
    { configKey: 'from_address', configValue: config.fromAddress, isSecret: false },
    { configKey: 'smtp_host', configValue: config.smtpHost ?? '', isSecret: false },
    { configKey: 'smtp_port', configValue: config.smtpPort, isSecret: false },
    { configKey: 'smtp_username', configValue: config.smtpUsername ?? '', isSecret: false },
    {
      configKey: 'smtp_encryption',
      configValue: config.smtpEncryption,
      isSecret: false,
    },
  ]

  // Only include secret fields when the user has entered a new value
  if (config.resendApiKey && config.resendApiKey !== MASKED_SECRET) {
    entries.push({
      configKey: 'resend_api_key',
      configValue: config.resendApiKey,
      isSecret: true,
    })
  }

  if (config.smtpPassword && config.smtpPassword !== MASKED_SECRET) {
    entries.push({
      configKey: 'smtp_password',
      configValue: config.smtpPassword,
      isSecret: true,
    })
  }

  return entries.map((entry) => ({
    configType: 'email' as const,
    configKey: entry.configKey,
    configValue: entry.configValue,
    isSecret: entry.isSecret,
  }))
}

/**
 * Parses SMS channel configuration from realm config rows
 * (`configType='sms'`)。键名与 `backend/core/src/third/sms.rs` 的
 * `SMS_CONFIG_KEYS` 同步；密文行（access_key_secret/auth_token）回显为
 * 服务端掩码值，保存时经 `buildSmsConfigRequest` 跳过未改动的掩码。
 */
export function parseSmsConfig(configs: RealmConfigResponse[]): SmsConfigForm {
  const smsConfigs = configs.filter((c) => c.configType === 'sms')

  const find = (key: string) => smsConfigs.find((c) => c.configKey === key)

  return {
    provider: (find('provider')?.configValue as 'aliyun' | 'twilio') || 'aliyun',
    aliyunAccessKeyId: find('aliyun_access_key_id')?.configValue ?? undefined,
    aliyunAccessKeySecret: find('aliyun_access_key_secret')?.configValue ?? undefined,
    aliyunSignName: find('aliyun_sign_name')?.configValue ?? undefined,
    aliyunTemplateCode: find('aliyun_template_code')?.configValue ?? undefined,
    twilioAccountSid: find('twilio_account_sid')?.configValue ?? undefined,
    twilioAuthToken: find('twilio_auth_token')?.configValue ?? undefined,
    twilioFrom: find('twilio_from')?.configValue ?? undefined,
    twilioContentSid: find('twilio_content_sid')?.configValue ?? undefined,
  }
}

/**
 * Builds SMS channel rows for the batch upsert operation. Secret fields
 * (aliyun_access_key_secret / twilio_auth_token) are only included when the
 * user has entered a new value — the masked placeholder never round-trips, so
 * unchanged credentials are preserved server-side (email form precedent).
 */
export function buildSmsConfigRequest(config: SmsConfigForm): UpsertRealmConfigRequest[] {
  const entries: {
    configKey: string
    configValue: string
    isSecret: boolean
  }[] = [
    { configKey: 'provider', configValue: config.provider, isSecret: false },
    {
      configKey: 'aliyun_access_key_id',
      configValue: config.aliyunAccessKeyId ?? '',
      isSecret: false,
    },
    { configKey: 'aliyun_sign_name', configValue: config.aliyunSignName ?? '', isSecret: false },
    {
      configKey: 'aliyun_template_code',
      configValue: config.aliyunTemplateCode ?? '',
      isSecret: false,
    },
    {
      configKey: 'twilio_account_sid',
      configValue: config.twilioAccountSid ?? '',
      isSecret: false,
    },
    { configKey: 'twilio_from', configValue: config.twilioFrom ?? '', isSecret: false },
    {
      configKey: 'twilio_content_sid',
      configValue: config.twilioContentSid ?? '',
      isSecret: false,
    },
  ]

  if (config.aliyunAccessKeySecret && config.aliyunAccessKeySecret !== MASKED_SECRET) {
    entries.push({
      configKey: 'aliyun_access_key_secret',
      configValue: config.aliyunAccessKeySecret,
      isSecret: true,
    })
  }

  if (config.twilioAuthToken && config.twilioAuthToken !== MASKED_SECRET) {
    entries.push({
      configKey: 'twilio_auth_token',
      configValue: config.twilioAuthToken,
      isSecret: true,
    })
  }

  return entries.map((entry) => ({
    configType: 'sms' as const,
    configKey: entry.configKey,
    configValue: entry.configValue,
    isSecret: entry.isSecret,
  }))
}

/** LDAP 表单默认值（从未配置过的 Realm 打开即为该默认表单，无空态页面）。 */
export function emptyLdapConfig(): LdapConfigState {
  return {
    enabled: false,
    url: '',
    starttls: false,
    baseDn: '',
    bindDn: '',
    bindPassword: '',
    userFilter: '',
    mailAttribute: 'mail',
    displayNameAttribute: '',
    hasBindPassword: false,
  }
}

/**
 * Parses LDAP directory configuration from realm config rows
 * (`configType='ldap'`)：`settings` 行 JSON 回显（线传输 camelCase），畸形
 * JSON 回退默认值（fail-closed）；`bind_password` 行值恒掩码 null，密码字段
 * 一律置空并以行存在性推断 `hasBindPassword`。
 */
export function parseLdapConfig(configs: RealmConfigResponse[]): LdapConfigState {
  const defaults = emptyLdapConfig()
  const hasBindPassword = configs.some(
    (c) => c.configType === 'ldap' && c.configKey === 'bind_password'
  )
  const settings = configs.find((c) => c.configType === 'ldap' && c.configKey === 'settings')
  if (!settings) {
    return { ...defaults, hasBindPassword }
  }

  try {
    const parsed = JSON.parse(settings.configValue ?? '{}') as Record<string, unknown>
    return {
      enabled: typeof parsed['enabled'] === 'boolean' ? parsed['enabled'] : false,
      url: typeof parsed['url'] === 'string' ? parsed['url'] : '',
      starttls: typeof parsed['starttls'] === 'boolean' ? parsed['starttls'] : false,
      baseDn: typeof parsed['baseDn'] === 'string' ? parsed['baseDn'] : '',
      bindDn: typeof parsed['bindDn'] === 'string' ? parsed['bindDn'] : '',
      bindPassword: '',
      userFilter: typeof parsed['userFilter'] === 'string' ? parsed['userFilter'] : '',
      mailAttribute:
        typeof parsed['mailAttribute'] === 'string' && parsed['mailAttribute']
          ? parsed['mailAttribute']
          : 'mail',
      displayNameAttribute:
        typeof parsed['displayNameAttribute'] === 'string' ? parsed['displayNameAttribute'] : '',
      hasBindPassword,
    }
  } catch (error) {
    console.error('Failed to parse LDAP config:', error)
    return { ...defaults, hasBindPassword }
  }
}

/**
 * Builds LDAP config rows for the batch upsert operation.
 * `settings` 行：行级 `enabled` 与 JSON `enabled` 同值提交（后端以 JSON 为
 * 唯一判定源，行级列仅作展示冗余）；`bind_password` 行仅在填写了新密码时
 * 提交——留空即省略该行，后端按“留空保留旧值”沿用已存密码。
 */
export function buildLdapConfigRequest(config: LdapConfigForm): UpsertRealmConfigRequest[] {
  const rows: UpsertRealmConfigRequest[] = [
    {
      configType: 'ldap',
      configKey: 'settings',
      configValue: JSON.stringify({
        enabled: config.enabled,
        url: config.url,
        starttls: config.starttls,
        baseDn: config.baseDn,
        bindDn: config.bindDn ? config.bindDn : null,
        userFilter: config.userFilter,
        mailAttribute: config.mailAttribute,
        displayNameAttribute: config.displayNameAttribute ? config.displayNameAttribute : null,
      }),
      isSecret: false,
      enabled: config.enabled,
    },
  ]

  if (config.bindPassword) {
    rows.push({
      configType: 'ldap',
      configKey: 'bind_password',
      configValue: config.bindPassword,
      isSecret: true,
      enabled: config.enabled,
    })
  }

  return rows
}

/**
 * Empty white-label form values. All fields default to `null` so the form
 * starts with no branding applied (terminal pages fall back to Herald defaults).
 */
export function emptyWhiteLabelConfig(): WhiteLabelConfigForm {
  return {
    brandName: null,
    logoUrl: null,
    faviconUrl: null,
    accentColor: null,
    background: null,
    footerText: null,
    loginTitle: null,
    loginSubtitle: null,
    registerTitle: null,
    registerSubtitle: null,
  }
}

/**
 * Safely parses an unknown value (e.g. a backend `WhiteLabelConfig` object or
 * raw JSON) into a `WhiteLabelConfigForm`. Invalid or missing fields fall back
 * to `null`, so a malformed stored config never crashes the admin form.
 */
export function normalizeWhiteLabelConfig(value: unknown): WhiteLabelConfigForm {
  const candidate =
    typeof value === 'object' && value !== null
      ? { brandName: null, faviconUrl: null, ...value }
      : value
  const parsed = whiteLabelConfigSchema.safeParse(candidate)
  if (!parsed.success) {
    return emptyWhiteLabelConfig()
  }
  return parsed.data
}

/**
 * Normalizes a single string field: trims whitespace and converts empty strings
 * to `null` (the backend treats `null` and empty string equivalently via its
 * own `normalize_optional_string`, but we send `null` to keep the wire shape clean).
 */
function normalizeOptionalString(value: string | null): string | null {
  if (value === null) return null
  const trimmed = value.trim()
  return trimmed === '' ? null : trimmed
}

/**
 * Normalizes the background field: a background with an empty `value` collapses
 * to `null` so the backend does not store a background with no value.
 */
function normalizeBackground(
  background: WhiteLabelBackgroundForm | null
): WhiteLabelBackgroundForm | null {
  if (!background) return null
  const trimmedValue = background.value.trim()
  if (trimmedValue === '') return null
  return { type: background.type, value: trimmedValue }
}

/**
 * Converts form values into the backend PUT /draft (or POST /publish) request
 * body. Empty strings are normalized to `null`; whitespace is trimmed. The
 * returned shape matches the generated `UpdateWhiteLabelConfigRequest`.
 */
export function toUpdateWhiteLabelConfigRequest(
  config: WhiteLabelConfigForm
): UpdateWhiteLabelConfigRequest {
  return {
    brandName: normalizeOptionalString(config.brandName),
    logoUrl: normalizeOptionalString(config.logoUrl),
    faviconUrl: normalizeOptionalString(config.faviconUrl),
    accentColor: normalizeOptionalString(config.accentColor),
    background: normalizeBackground(config.background),
    footerText: normalizeOptionalString(config.footerText),
    loginTitle: normalizeOptionalString(config.loginTitle),
    loginSubtitle: normalizeOptionalString(config.loginSubtitle),
    registerTitle: normalizeOptionalString(config.registerTitle),
    registerSubtitle: normalizeOptionalString(config.registerSubtitle),
  }
}

/**
 * Empty custom-domain form values. `hostname` defaults to `null` so the form
 * starts with no custom login domain configured.
 */
export function emptyCustomDomainConfig(): CustomDomainConfigForm {
  return {
    hostname: null,
  }
}

/**
 * Safely parses an unknown value (e.g. a backend `CustomDomainConfig` object or
 * raw JSON) into a `CustomDomainConfigForm`. Invalid or missing fields fall back
 * to `emptyCustomDomainConfig()`, so a malformed stored config never crashes the
 * admin form. Used by the settings tab to normalize `published`.
 */
export function normalizeCustomDomainConfig(value: unknown): CustomDomainConfigForm {
  const parsed = customDomainConfigSchema.safeParse(value)
  if (!parsed.success) {
    return emptyCustomDomainConfig()
  }
  return parsed.data
}

/**
 * Converts form values into the backend PUT request body. The hostname is
 * trimmed and empty strings are normalized to `null`. The returned shape matches
 * the generated `UpdateCustomDomainConfigRequest` (`{ hostname: string | null }`).
 */
export function toUpdateCustomDomainConfigRequest(
  config: CustomDomainConfigForm
): UpdateCustomDomainConfigRequest {
  return {
    hostname: normalizeOptionalString(config.hostname),
  }
}
