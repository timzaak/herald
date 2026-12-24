// Low-level HTTP wrappers for the device-code endpoints so demo tests can drive the "CLI tool" side of the
// flow without UI.

import { type APIRequestContext, type Page } from '@playwright/test'

const BASE_URL = process.env.BASE_URL || 'http://localhost:3000'


export interface DeviceAuthorizeResponse {
  device_code: string
  user_code: string
  verification_uri: string
  verification_uri_complete: string
  expires_in: number
  interval: number
}

export interface DeviceTokenResponse {
  access_token: string
  token_type: string
  expires_in: number
}

export interface DeviceTokenErrorResponse {
  error: string
  error_description: string
}

export interface SeedDeviceCodeClientAppResult {
  clientId: string
  appId: string
}


export async function getSessionCookie(page: Page): Promise<string> {
  const cookies = await page.context().cookies()
  const xAuth = cookies.find((c) => c.name === 'X-Auth')
  if (!xAuth) {
    throw new Error('[device-api] X-Auth cookie not found. Is the user logged in?')
  }
  return xAuth.value
}


// request inherits the browser context's auth cookies — call AFTER the page is authenticated.
export async function seedDeviceCodeClientApp(
  request: APIRequestContext,
  realmId: string,
  appName: string = 'Device Code Test App',
): Promise<SeedDeviceCodeClientAppResult> {
  const clientId = `device-test-${Date.now()}`

  const response = await request.post(`${BASE_URL}/api/client`, {
    data: {
      clientId,
      name: appName,
      description: 'Auto-created client app for device code demo tests',
      redirectUris: ['https://example.com/callback'],
      enabled: true,
      deviceCodeGrantEnabled: true,
    },
  })

  if (!response.ok()) {
    const body = await response.text()
    throw new Error(
      `[device-api] Failed to seed device code client app: ${response.status()} ${body}`,
    )
  }

  const data = await response.json()
  const appId: string = data.id

  console.log(
    `[device-api] Seeded client app "${appName}" (clientId=${clientId}, appId=${appId}) in realm "${realmId}"`,
  )

  return { clientId, appId }
}


// Content-Type must be application/x-www-form-urlencoded per RFC 8628.
export async function deviceAuthorize(
  baseUrl: string = BASE_URL,
  realmId: string,
  clientId: string,
): Promise<DeviceAuthorizeResponse> {
  const params = new URLSearchParams()
  params.append('client_id', clientId)

  const response = await fetch(`${baseUrl}/api/device/${realmId}/authorize`, {
    method: 'POST',
    headers: {
      'Content-Type': 'application/x-www-form-urlencoded',
    },
    body: params.toString(),
  })

  if (!response.ok) {
    const body = await response.text()
    throw new Error(
      `[device-api] deviceAuthorize failed: ${response.status} ${body}`,
    )
  }

  const data: DeviceAuthorizeResponse = await response.json()
  console.log(
    `[device-api] Authorized: user_code=${data.user_code}, device_code=${data.device_code.substring(0, 8)}...`,
  )
  return data
}


// Content-Type must be x-www-form-urlencoded per RFC 8628; loop with handling for authorization_pending/slow_down.
export async function deviceTokenPoll(
  baseUrl: string = BASE_URL,
  realmId: string,
  deviceCode: string,
): Promise<DeviceTokenResponse | DeviceTokenErrorResponse> {
  const params = new URLSearchParams()
  params.append('grant_type', 'urn:ietf:params:oauth:grant-type:device_code')
  params.append('device_code', deviceCode)

  const response = await fetch(`${baseUrl}/api/device/${realmId}/token`, {
    method: 'POST',
    headers: {
      'Content-Type': 'application/x-www-form-urlencoded',
    },
    body: params.toString(),
  })

  const data = await response.json()

  if (response.ok) {
    return data as DeviceTokenResponse
  }

  return data as DeviceTokenErrorResponse
}


// Requires an authenticated session (X-Auth cookie).
export async function deviceVerify(
  baseUrl: string = BASE_URL,
  realmId: string,
  userCode: string,
  sessionCookie: string,
): Promise<{ client_app_name: string; client_app_icon_url: string | null }> {
  const response = await fetch(`${baseUrl}/api/device/${realmId}/verify`, {
    method: 'POST',
    headers: {
      'Content-Type': 'application/json',
      Cookie: `X-Auth=${sessionCookie}`,
    },
    body: JSON.stringify({ user_code: userCode }),
  })

  if (!response.ok) {
    const body = await response.text()
    throw new Error(
      `[device-api] deviceVerify failed: ${response.status} ${body}`,
    )
  }

  return await response.json()
}


// Requires an authenticated session (X-Auth cookie).
export async function deviceConfirm(
  baseUrl: string = BASE_URL,
  realmId: string,
  userCode: string,
  approved: boolean,
  sessionCookie: string,
): Promise<{ status: string }> {
  const response = await fetch(`${baseUrl}/api/device/${realmId}/confirm`, {
    method: 'POST',
    headers: {
      'Content-Type': 'application/json',
      Cookie: `X-Auth=${sessionCookie}`,
    },
    body: JSON.stringify({ user_code: userCode, approved }),
  })

  if (!response.ok) {
    const body = await response.text()
    throw new Error(
      `[device-api] deviceConfirm failed: ${response.status} ${body}`,
    )
  }

  return await response.json()
}
