
const rawBaseUrl =
  process.env.API_BASE_URL ||
  process.env.BASE_URL?.replace(/:\d+/, ':8080') ||
  'http://localhost:8080'
export const API_EXT_BASE_URL = rawBaseUrl + '/api/ext'

export const BACKEND_BASE_URL = rawBaseUrl

function authHeaders(apiKey: string): Record<string, string> {
  return {
    'X-API-Key': apiKey,
    'Accept': 'application/json',
  }
}

// Uses Node fetch directly to bypass any Playwright proxy interference.
export async function makeExtApiRequest(options: {
  apiKey: string
  method: string
  path: string
  body?: unknown
}): Promise<{ status: number; body: unknown }> {
  const { apiKey, method, path, body } = options
  const url = `${API_EXT_BASE_URL}${path}`
  const headers = authHeaders(apiKey)
  if (body !== undefined) {
    headers['Content-Type'] = 'application/json'
  }

  const response = await fetch(url, {
    method,
    headers,
    body: body !== undefined ? JSON.stringify(body) : undefined,
  })

  let responseBody: unknown
  const contentType = response.headers.get('content-type') || ''
  if (contentType.includes('application/json')) {
    responseBody = await response.json().catch(() => response.text())
  } else {
    responseBody = await response.text()
  }

  return {
    status: response.status,
    body: responseBody,
  }
}

export async function callExtApiWithApiKey(
  apiKey: string,
  path: string
): Promise<number> {
  const result = await makeExtApiRequest({
    apiKey,
    method: 'GET',
    path,
  })
  return result.status
}

export async function postExtApiWithApiKey(
  apiKey: string,
  path: string,
  body: unknown
): Promise<{ status: number; body: unknown }> {
  return makeExtApiRequest({
    apiKey,
    method: 'POST',
    path,
    body,
  })
}
