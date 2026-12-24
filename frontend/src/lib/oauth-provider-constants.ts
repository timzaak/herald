export type ProviderType =
  | 'google'
  | 'github'
  | 'facebook'
  | 'apple'
  | 'discord'
  | 'wechat'
  | 'wechat_miniprogram'

export const PROVIDER_TYPES: readonly ProviderType[] = [
  'google',
  'github',
  'facebook',
  'apple',
  'discord',
  'wechat',
  'wechat_miniprogram',
] as const

export const PROVIDER_DISPLAY_NAMES: Record<ProviderType, string> = {
  google: 'Google',
  github: 'GitHub',
  facebook: 'Facebook',
  apple: 'Apple',
  discord: 'Discord',
  wechat: 'WeChat',
  wechat_miniprogram: 'WeChat Mini Program',
}

export const DEFAULT_SCOPES: Record<ProviderType, string[]> = {
  // OIDC standard scopes: `openid` is required for an ID Token; `email`
  // returns email + email_verified; `profile` returns name/picture/locale.
  // Legacy `https://www.googleapis.com/auth/userinfo.*` URLs are deprecated.
  google: ['openid', 'email', 'profile'],
  github: ['user:email'],
  facebook: ['email'],
  apple: ['name', 'email'],
  // `identify` returns id/username/global_name/avatar; `email` returns the bound
  // address plus `verified` — without `email` the callback rejects.
  discord: ['identify', 'email'],
  wechat: ['snsapi_login'],
  wechat_miniprogram: [],
}
