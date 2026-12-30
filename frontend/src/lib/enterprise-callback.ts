import type { LoginSearchParams } from './schemas/search-params'

// The ACS returns to /login with only org_id and an opaque challenge or error.
// Restore the initiating tab's realm path and OAuth context before routing.
const key = 'herald.saml.return'
export function samlReturnUrl(
  origin: string,
  path: string,
  org: string,
  client: string,
  search: LoginSearchParams
) {
  const target = new URL(path, origin)
  target.searchParams.set('orgId', org)
  target.searchParams.set('oauthClientId', client)
  for (const [name, value] of Object.entries({
    codeChallenge: search.codeChallenge ?? search.code_challenge,
    codeChallengeMethod: search.codeChallengeMethod ?? search.code_challenge_method,
    scope: search.scope,
    nonce: search.nonce,
  })) {
    if (value) target.searchParams.set(name, value)
  }
  if (search.redirectUri) target.searchParams.set('redirectUri', search.redirectUri)
  if (search.state) target.searchParams.set('state', search.state)
  return target
}

// Use only the SP metadata served by this deployment, never a query-supplied
// host or IdP metadata. The ACS path must identify this exact organization.
export function samlCallbackOrigin(xml: string, realm: string, org: string) {
  const doc = new DOMParser().parseFromString(xml, 'application/xml')
  const acs = doc.getElementsByTagNameNS(
    'urn:oasis:names:tc:SAML:2.0:metadata',
    'AssertionConsumerService'
  )
  const target = acs[0]?.getAttribute('Location')
  if (doc.doctype || doc.querySelector('parsererror') || acs.length !== 1 || !target)
    throw new Error()
  const url = new URL(target)
  if (
    (url.protocol !== 'https:' &&
      !(url.protocol === 'http:' && ['localhost', '127.0.0.1'].includes(url.hostname))) ||
    url.username ||
    url.password ||
    url.search ||
    url.hash ||
    url.pathname !==
      '/api/auth/saml/' + encodeURIComponent(realm) + '/' + encodeURIComponent(org) + '/acs'
  )
    throw new Error()
  return url.origin
}

export function startSaml(realm: string, org: string, client: string, search: LoginSearchParams) {
  const url = new URL(
    '/api/auth/saml/' + encodeURIComponent(realm) + '/' + encodeURIComponent(org) + '/login',
    location.origin
  )
  const params = {
    oauth_client_id: client,
    redirect_uri: search.redirectUri,
    state: search.state,
    code_challenge: search.codeChallenge ?? search.code_challenge,
    code_challenge_method: search.codeChallengeMethod ?? search.code_challenge_method,
    scope: search.scope,
    nonce: search.nonce,
  }
  for (const [name, value] of Object.entries(params)) if (value) url.searchParams.set(name, value)
  const target = samlReturnUrl(location.origin, location.pathname, org, client, search)
  sessionStorage.setItem(key, JSON.stringify({ target: target.href, expires: Date.now() + 600000 }))
  return url.href
}

export function restoreSamlCallback() {
  if (location.pathname !== '/login') return
  const params = new URLSearchParams(location.search)
  const challenge = params.get('org_challenge')
  const error = params.get('enterprise_error')
  if (!challenge && !error) return
  history.replaceState(history.state, '', '/auth/login?enterpriseError=expired_context')
  try {
    const stored = sessionStorage.getItem(key)
    sessionStorage.removeItem(key)
    const { target, expires } = JSON.parse(stored ?? '{}')
    const url = new URL(target)
    if (
      url.origin !== location.origin ||
      !/^\/(?:[^/]+\/)?auth\/login$/.test(url.pathname) ||
      !url.searchParams.get('orgId') ||
      url.searchParams.get('orgId') !== params.get('org_id') ||
      !(expires > Date.now())
    )
      return
    if (error) url.searchParams.set('enterpriseError', error)
    else if (challenge) url.searchParams.set('orgChallenge', challenge)
    history.replaceState(history.state, '', url)
  } catch {
    // An absent or expired local context must not select a realm from a callback.
  }
}
export function scrubEnterpriseParams() {
  const url = new URL(location.href)
  for (const name of ['orgChallenge', 'org_challenge', 'enterpriseError', 'enterprise_error'])
    url.searchParams.delete(name)
  history.replaceState(history.state, '', url)
}
