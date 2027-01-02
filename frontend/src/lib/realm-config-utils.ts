import type {
  ConfigType,
  RealmConfigResponse,
  UpdateWhiteLabelConfigRequest,
  UpdateCustomDomainConfigRequest,
  UpsertRealmConfigRequest,
} from '@/lib/api-generated'
import {
  whiteLabelConfigSchema,
  customDomainConfigSchema,
  type TOTPConfigForm,
  type EmailConfigForm,
  type SmsConfigForm,
  type WhiteLabelConfigForm,
  type WhiteLabelBackgroundForm,
  type CustomDomainConfigForm,
  type LdapConfigForm,
  type LdapConfigState,
} from '@/lib/schemas/realm-config'

/** Parse the TOTP settings row: backend snake_case → frontend camelCase. */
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
 * A missing or non-'true' row reads as `false` (fail-closed): deployment
 * defaults are guaranteed by backend seed rows, never by the UI assuming them.
 */
export function parseBoolConfigValue(
  configs: RealmConfigResponse[],
  configType: ConfigType,
  configKey = 'enabled'
): boolean {
  const row = configs.find((c) => c.configType === configType && c.configKey === configKey)
  return row?.configValue === 'true'
}

/** A missing row reads as '' (a clearable setting stores nothing until first set). */
export function parseStringConfigValue(
  configs: RealmConfigResponse[],
  configType: ConfigType,
  configKey: string
): string {
  const row = configs.find((c) => c.configType === configType && c.configKey === configKey)
  return row?.configValue?.trim() ?? ''
}

/** Frontend camelCase → backend snake_case for upsert. */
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

/** Row-active column stays `true`; the switch value lives in `configValue`. */
export function buildBoolConfigRow(
  configType: ConfigType,
  configKey: string,
  value: boolean
): UpsertRealmConfigRequest {
  return {
    configType,
    configKey,
    configValue: value ? 'true' : 'false',
    isSecret: false,
    enabled: true,
  }
}

/** Row-active column stays `true`; the string value lives in `configValue`. */
export function buildStringConfigRow(
  configType: ConfigType,
  configKey: string,
  configValue: string
): UpsertRealmConfigRequest {
  return {
    configType,
    configKey,
    configValue,
    isSecret: false,
    enabled: true,
  }
}

/** Masked placeholder returned by backend for secret fields */
const MASKED_SECRET = '••••••••'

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
 * Secret fields (resendApiKey, smtpPassword) are only included when changed
 * (i.e. differing from the masked placeholder). Empty rows are omitted — the
 * batch upsert rejects empty `config_value` (#17); cleared saved rows are
 * deleted via `clearedEmailConfigKeys` instead.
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
  ].filter((entry) => entry.configValue !== '')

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
 * 解析 `configType='sms'` 配置行（键名与 backend `SMS_CONFIG_KEYS` 同步）；
 * 密文行回显服务端掩码，保存时经 `buildSmsConfigRequest` 跳过未改动掩码。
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
 * Secret fields only included when newly entered — the masked placeholder
 * never round-trips, so unchanged credentials are preserved server-side.
 * Empty rows are omitted: the batch upsert rejects empty `config_value`
 * (#17); cleared saved rows are deleted via `clearedSmsConfigKeys`.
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
  ].filter((entry) => entry.configValue !== '')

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

/**
 * Non-secret keys whose saved value the form now leaves empty. The batch
 * upsert cannot carry an empty `config_value` (#17), so these rows must be
 * deleted or the stale value silently stays in effect. Secrets never appear:
 * they do not round-trip (masked), and blank means "keep existing".
 */
function clearedKeys(
  fields: Array<[key: string, current: string | undefined, prior: string | undefined]>
): string[] {
  return fields.filter(([, current, prior]) => prior && !current).map(([key]) => key)
}

/** Cleared saved email rows to delete alongside `buildEmailConfigRequest`. */
export function clearedEmailConfigKeys(config: EmailConfigForm, saved: EmailConfigForm): string[] {
  return clearedKeys([
    ['from_address', config.fromAddress, saved.fromAddress],
    ['smtp_host', config.smtpHost, saved.smtpHost],
    ['smtp_port', config.smtpPort, saved.smtpPort],
    ['smtp_username', config.smtpUsername, saved.smtpUsername],
    ['smtp_encryption', config.smtpEncryption, saved.smtpEncryption],
  ])
}

/** Cleared saved SMS rows to delete alongside `buildSmsConfigRequest`. */
export function clearedSmsConfigKeys(config: SmsConfigForm, saved: SmsConfigForm): string[] {
  return clearedKeys([
    ['aliyun_access_key_id', config.aliyunAccessKeyId, saved.aliyunAccessKeyId],
    ['aliyun_sign_name', config.aliyunSignName, saved.aliyunSignName],
    ['aliyun_template_code', config.aliyunTemplateCode, saved.aliyunTemplateCode],
    ['twilio_account_sid', config.twilioAccountSid, saved.twilioAccountSid],
    ['twilio_from', config.twilioFrom, saved.twilioFrom],
    ['twilio_content_sid', config.twilioContentSid, saved.twilioContentSid],
  ])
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
 * 解析 `configType='ldap'` 配置：`settings` 行 JSON 回显，畸形 JSON 回退默认值
 * （fail-closed）；`bind_password` 行值恒掩码，密码字段置空并以行存在性推断
 * `hasBindPassword`。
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
 * `settings` 行级 `enabled` 与 JSON `enabled` 同值提交（后端以 JSON 为唯一判定源）；
 * `bind_password` 行仅在填写新密码时提交——留空即省略，后端按“留空保留旧值”沿用。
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

/** All fields default to `null` (terminal pages fall back to Herald defaults). */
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
 * Safely parse an unknown value into a `WhiteLabelConfigForm`; invalid fields
 * fall back to `null` so a malformed stored config never crashes the admin form.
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
 * Trim and convert '' to `null`; the backend treats null/'' equivalently, but
 * we send `null` to keep the wire shape clean.
 */
function normalizeOptionalString(value: string | null): string | null {
  if (value === null) return null
  const trimmed = value.trim()
  return trimmed === '' ? null : trimmed
}

/** A background with an empty value collapses to `null`. */
function normalizeBackground(
  background: WhiteLabelBackgroundForm | null
): WhiteLabelBackgroundForm | null {
  if (!background) return null
  const trimmedValue = background.value.trim()
  if (trimmedValue === '') return null
  return { type: background.type, value: trimmedValue }
}

/** Form values → PUT /draft (or POST /publish) body: '' → `null`, whitespace trimmed. */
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

export function emptyCustomDomainConfig(): CustomDomainConfigForm {
  return {
    hostname: null,
  }
}

/**
 * Safely parse an unknown value into a `CustomDomainConfigForm`; invalid input
 * falls back to `emptyCustomDomainConfig()` so a malformed config never crashes.
 */
export function normalizeCustomDomainConfig(value: unknown): CustomDomainConfigForm {
  const parsed = customDomainConfigSchema.safeParse(value)
  if (!parsed.success) {
    return emptyCustomDomainConfig()
  }
  return parsed.data
}

export function toUpdateCustomDomainConfigRequest(
  config: CustomDomainConfigForm
): UpdateCustomDomainConfigRequest {
  return {
    hostname: normalizeOptionalString(config.hostname),
  }
}
