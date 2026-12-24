// Forges signed WeChat payment notifications driving the real verify -> decrypt -> idempotency -> amount-check ->
// fulfil pipeline. Signature = RSA-SHA256 over "{timestamp}\n{nonce}\n{body}\n" (trailing newline); the
// platform_public_key realm_config override lets a locally generated keypair verify with zero network; rejections
// reply 422 {"code":"FAIL"} and MUST NOT mutate attempt state.
// BYTE-CONSISTENCY (load-bearing): sign the exact raw body Buffer; never pass a serializable object instead of
// `data: rawBody` — Playwright would re-serialize and invalidate the signature.

import { createCipheriv, createSign, generateKeyPairSync, randomBytes } from 'crypto'
import { type APIRequestContext, type APIResponse } from '@playwright/test'

const BASE_URL = process.env.BASE_URL || 'http://localhost:3000'
const API_TIMEOUT = 10_000

export const WECHAT_WEBHOOK_ROUTE = (realmId: string): string =>
  `/api/third/pay/${realmId}/wechat/webhooks`

export interface WechatRsaKeyPair {
  privateKeyPem: string
  publicKeyPem: string
}

export function generateWechatRsaKeyPair(): WechatRsaKeyPair {
  const { publicKey, privateKey } = generateKeyPairSync('rsa', {
    modulusLength: 2048,
    publicKeyEncoding: { type: 'spki', format: 'pem' },
    privateKeyEncoding: { type: 'pkcs8', format: 'pem' },
  })
  return { privateKeyPem: privateKey, publicKeyPem: publicKey }
}

export interface WechatDemoKeyMaterial {
  merchantPrivateKeyPem: string
  platform: WechatRsaKeyPair
  /** Exactly 32 bytes — enforced by `WechatPayClient` construction. */
  apiV3Key: string
}

export function generateWechatDemoKeyMaterial(): WechatDemoKeyMaterial {
  return {
    merchantPrivateKeyPem: generateWechatRsaKeyPair().privateKeyPem,
    platform: generateWechatRsaKeyPair(),
    apiV3Key: randomBytes(16).toString('hex'), // 32 hex chars = 32 bytes
  }
}

export interface WechatCallbackInput {
  /** WeChat notification id — the `payment_event` idempotency key. */
  eventId: string
  outTradeNo: string
  transactionId: string
  /** e.g. 'SUCCESS' (fulfils) or anything else (no state change). */
  tradeState: string
  /** Total in fen; MUST equal `payment_attempts.amount` or the callback is
   * rejected with 422 (amount mismatch). */
  amountTotal: number
  currency?: string
  apiV3Key: string
  /** Platform private key matching the seeded `platform_public_key` override —
   * signs the callback. */
  platformPrivateKeyPem: string
  /** Override the signing key (e.g. a rogue keypair) to force the
   * signature-rejection scenario. */
  signingPrivateKeyPem?: string
}

export interface ForgedWechatCallback {
  rawBody: Buffer
  headers: Record<string, string>
}

function encryptResource(plaintextJson: string, apiV3Key: string): {
  ciphertext: string
  associated_data: string
  nonce: string
} {
  const associatedData = 'transaction'
  // The resource nonce is transmitted as a PLAIN 12-char string (backend consumes raw UTF-8 bytes, not base64);
    // 6 random bytes hex-encoded yield exactly 12 ASCII characters.
  const nonce = randomBytes(6).toString('hex')
  const cipher = createCipheriv('aes-256-gcm', Buffer.from(apiV3Key, 'utf8'), Buffer.from(nonce, 'utf8'))
  cipher.setAAD(Buffer.from(associatedData, 'utf8'))
  const encrypted = Buffer.concat([cipher.update(plaintextJson, 'utf8'), cipher.final()])
  const tag = cipher.getAuthTag()
  return {
    ciphertext: Buffer.concat([encrypted, tag]).toString('base64'),
    associated_data: associatedData,
    nonce,
  }
}

export function forgeWechatCallback(input: WechatCallbackInput): ForgedWechatCallback {
  const resource = {
    out_trade_no: input.outTradeNo,
    transaction_id: input.transactionId,
    trade_state: input.tradeState,
    amount: { total: input.amountTotal, currency: input.currency ?? 'CNY' },
    success_time: new Date().toISOString(),
  }
  const encrypted = encryptResource(JSON.stringify(resource), input.apiV3Key)
  const payload = {
    id: input.eventId,
    create_time: new Date().toISOString(),
    resource_type: 'encrypt-resource',
    event_type: 'TRANSACTION.SUCCESS',
    summary: '支付成功',
    resource: encrypted,
  }
  const rawBody = Buffer.from(JSON.stringify(payload), 'utf8')

  const timestamp = Math.floor(Date.now() / 1000).toString()
  const nonce = randomBytes(16).toString('hex')
  // Trailing newline is part of the signed message (client.rs::verify_callback).
  const message = `${timestamp}\n${nonce}\n${rawBody.toString('utf8')}\n`
  const signer = createSign('RSA-SHA256')
  signer.update(message, 'utf8')
  const signature = signer.sign(
    input.signingPrivateKeyPem ?? input.platformPrivateKeyPem,
    'base64',
  )

  return {
    rawBody,
    headers: {
      'Content-Type': 'application/json',
      'Wechatpay-Timestamp': timestamp,
      'Wechatpay-Nonce': nonce,
      'Wechatpay-Signature': signature,
      'Wechatpay-Serial': 'DEMO-PLATFORM-SERIAL',
    },
  }
}

/**
 * Deliver a forged callback. Returns the APIResponse so callers assert the
 * backend's SUCCESS (200) / FAIL (422) protocol responses.
 */
export async function deliverWechatCallback(
  request: APIRequestContext,
  realmId: string,
  forged: ForgedWechatCallback,
): Promise<APIResponse> {
  return request.post(`${BASE_URL}${WECHAT_WEBHOOK_ROUTE(realmId)}`, {
    headers: forged.headers,
    data: forged.rawBody, // Buffer — see byte-consistency caveat
    timeout: API_TIMEOUT,
  })
}
