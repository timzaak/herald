// Seed third-party credentials via API. Requires an authenticated APIRequestContext with an
// Authorization header (browser Bearer model).

import { type APIRequestContext } from '@playwright/test'

const BASE_URL = process.env.BASE_URL || 'http://localhost:3000'

export interface OAuthSeedInput {
  providerType: string
  clientId: string
  clientSecret: string
  scopes?: string[]
  enabled?: boolean
}

export async function seedOAuthConfig(
  request: APIRequestContext,
  realmId: string,
  input: OAuthSeedInput,
): Promise<void> {
  const response = await request.post(
    `${BASE_URL}/api/oauth-configs`,
    {
      data: {
        providerType: input.providerType,
        clientId: input.clientId,
        clientSecret: input.clientSecret,
        scopes: input.scopes,
        enabled: input.enabled ?? true,
      },
    },
  )

  if (response.status() === 409) {
    console.log(
      `[realm-seed] OAuth config for "${input.providerType}" already exists in realm "${realmId}", updating...`,
    )
    const updateResponse = await request.put(
      `${BASE_URL}/api/oauth-configs/${input.providerType}`,
      {
        data: {
          clientId: input.clientId,
          clientSecret: input.clientSecret,
          scopes: input.scopes,
          enabled: input.enabled ?? true,
        },
      },
    )
    if (!updateResponse.ok()) {
      const body = await updateResponse.text()
      throw new Error(
        `Failed to update OAuth config for "${input.providerType}": ${updateResponse.status()} ${body}`,
      )
    }
    console.log(`[realm-seed] OAuth config for "${input.providerType}" updated in realm "${realmId}"`)
    return
  }

  if (!response.ok()) {
    const body = await response.text()
    throw new Error(
      `Failed to create OAuth config for "${input.providerType}": ${response.status()} ${body}`,
    )
  }

  console.log(`[realm-seed] OAuth config for "${input.providerType}" seeded in realm "${realmId}"`)
}

interface BatchConfigItem {
  configType: string
  configKey: string
  configValue: string
  isSecret?: boolean
  enabled?: boolean
}

async function seedBatchConfigs(
  request: APIRequestContext,
  realmId: string,
  configs: BatchConfigItem[],
): Promise<void> {
  const response = await request.post(
    `${BASE_URL}/api/configs/batch`,
    {
      data: {
        configs: configs.map((c) => ({
          configType: c.configType,
          configKey: c.configKey,
          configValue: c.configValue,
          isSecret: c.isSecret ?? true,
          enabled: c.enabled ?? true,
        })),
      },
    },
  )

  if (!response.ok()) {
    const body = await response.text()
    throw new Error(
      `Failed to seed batch configs in realm "${realmId}": ${response.status()} ${body}`,
    )
  }

  console.log(
    `[realm-seed] ${configs.length} config(s) seeded in realm "${realmId}" (${configs[0]?.configType})`,
  )
}

export interface CreemSeedInput {
  apiKey: string
  webhookSecret: string
}

export async function seedCreemConfig(
  request: APIRequestContext,
  realmId: string,
  input: CreemSeedInput,
): Promise<void> {
  await seedBatchConfigs(request, realmId, [
    { configType: 'creem', configKey: 'api_key', configValue: input.apiKey, isSecret: true },
    { configType: 'creem', configKey: 'webhook_secret', configValue: input.webhookSecret, isSecret: true },
  ])
}

export interface StripeSeedInput {
  publishableKey: string
  secretKey: string
  webhookSecret: string
}

export async function seedStripeConfig(
  request: APIRequestContext,
  realmId: string,
  input: StripeSeedInput,
): Promise<void> {
  await seedBatchConfigs(request, realmId, [
    { configType: 'stripe', configKey: 'publishable_key', configValue: input.publishableKey, isSecret: false },
    { configType: 'stripe', configKey: 'api_key', configValue: input.secretKey, isSecret: true },
    { configType: 'stripe', configKey: 'webhook_secret', configValue: input.webhookSecret, isSecret: true },
  ])
}

// Key set mirrors backend/infra/src/wechatpay/mod.rs::REQUIRED_KEYS plus the two optional keys:
// base_url (points the v3 client at a local mock) and platform_public_key (callback-verification override)
export interface WechatSeedInput {
  appId: string
  mchId: string
  privateKeyPem: string
  serialNo: string
  /** Exactly 32 bytes (WechatPayClient enforces the length). */
  apiV3Key: string
  notifyUrl: string
  platformPublicKeyPem?: string
  baseUrl?: string
}

export async function seedWechatConfig(
  request: APIRequestContext,
  realmId: string,
  input: WechatSeedInput,
): Promise<void> {
  const configs: BatchConfigItem[] = [
    { configType: 'wechat', configKey: 'app_id', configValue: input.appId, isSecret: false },
    { configType: 'wechat', configKey: 'mch_id', configValue: input.mchId, isSecret: false },
    { configType: 'wechat', configKey: 'private_key', configValue: input.privateKeyPem, isSecret: true },
    { configType: 'wechat', configKey: 'serial_no', configValue: input.serialNo, isSecret: false },
    { configType: 'wechat', configKey: 'v3_key', configValue: input.apiV3Key, isSecret: true },
    { configType: 'wechat', configKey: 'notify_url', configValue: input.notifyUrl, isSecret: false },
  ]
  if (input.platformPublicKeyPem) {
    configs.push({
      configType: 'wechat', configKey: 'platform_public_key',
      configValue: input.platformPublicKeyPem, isSecret: false,
    })
  }
  if (input.baseUrl) {
    configs.push({
      configType: 'wechat', configKey: 'base_url',
      configValue: input.baseUrl, isSecret: false,
    })
  }
  await seedBatchConfigs(request, realmId, configs)
}

// Key set mirrors herald_core::third::email::read_email_config expectations
export interface EmailSmtpSeedInput {
  smtpHost: string
  smtpPort: string // string, parsed to u16 by backend
  smtpUsername: string
  smtpPassword: string
  smtpEncryption: string // "ssl" | "starttls"
  fromAddress: string
}

export async function seedEmailSmtpConfig(
  request: APIRequestContext,
  realmId: string,
  input: EmailSmtpSeedInput,
): Promise<void> {
  await seedBatchConfigs(request, realmId, [
    { configType: 'email', configKey: 'provider', configValue: 'smtp', isSecret: false },
    { configType: 'email', configKey: 'from_address', configValue: input.fromAddress, isSecret: false },
    { configType: 'email', configKey: 'smtp_host', configValue: input.smtpHost, isSecret: false },
    { configType: 'email', configKey: 'smtp_port', configValue: input.smtpPort, isSecret: false },
    { configType: 'email', configKey: 'smtp_username', configValue: input.smtpUsername, isSecret: false },
    { configType: 'email', configKey: 'smtp_password', configValue: input.smtpPassword, isSecret: true },
    { configType: 'email', configKey: 'smtp_encryption', configValue: input.smtpEncryption, isSecret: false },
  ])
}
