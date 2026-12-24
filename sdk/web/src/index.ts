/**
 * herald-auth-web — Herald official browser JavaScript SDK.
 * Framework-agnostic, zero runtime dependencies. See README for integration.
 */

export { createHeraldClient } from './config'
export type {
  HeraldClient,
  HeraldClientConfig,
  LocaleSetting,
  SetTokensPayload,
  TokenBridge,
} from './config'

export { HeraldError } from './errors'
export type { HeraldErrorKind, HeraldErrorInit } from './errors'

export { localStorageStorage, memoryStorage } from './storage'
export type { TokenStorage } from './storage'

// Accept-Language normalization, shared with host apps that inject their own
// auth headers (the frontend api-client mirrors the transport interceptor).
export { localeHeaderValue } from './transport'

// Call between passkey loginBegin and loginFinish.
export { performPasskeyAssertion } from './webauthn'
export type { AssertionResultJSON, PublicKeyCredentialRequestOptionsJSON } from './webauthn'

export type {
  BrowserTokenResponse,
  ConsentAgreement,
  EmailOtpConflict,
  EmailOtpSendResult,
  EmailOtpSent,
  HeraldCredentialClass,
  HeraldSession,
  LoginConsentRequired,
  LoginOauthRedirect,
  LoginRequiresSecondFactor,
  LoginResult,
  LoginSuccess,
  PasskeyLoginBeginResult,
  SecondFactor,
  SessionEvent,
  SmsOtpConflict,
  SmsOtpSendResult,
  SmsOtpSent,
  StatusResponse,
} from './types'

export type {
  EmailOtpSendPayload,
  EmailOtpVerifyPayload,
  LdapLoginPayload,
  LoginPayload,
  PasskeyLoginBeginPayload,
  PasskeyLoginFinishPayload,
  RegisterPayload,
  RequestPasswordResetPayload,
  SmsOtpSendPayload,
  SmsOtpVerifyPayload,
  TriggerVerifyEmailPayload,
  VerifyTotpPayload,
} from './auth'
