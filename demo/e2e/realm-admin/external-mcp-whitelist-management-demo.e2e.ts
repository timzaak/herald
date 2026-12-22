/**
 * External MCP Whitelist Management Demo.
 * @see docs/user-stories/integration/mcp-server-auth.md (US-MSA-001/002)
 */

import { test, expect } from '../fixtures/demo-auth.fixtures'
import type { APIRequestContext } from '@playwright/test'
import * as crypto from 'node:crypto'
import { verifyTestEnvironment } from '../helpers/environment-setup'
import { DEMO_USERS, clearSessionData, createAdminApiContext, loginAsAdmin, loginWithCredentials } from '../helpers/auth'
import {
  BASE_URL,
  generatePKCEPair,
  oauthAuthorize,
  seedOAuthClientApp,
} from '../helpers/oauth-helpers'
import { SettingsPage } from '../pages/settings-page'
import { EXT_MCP_LOCAL_RESOURCE_URI } from '../helpers/external-mcp-server-helpers'
import {
  cleanupExternalMcpWhitelistByUri,
  refreshOnExternalResource,
  seedExternalMcpWhitelistEntry,
  authorizeOnExternalResource,
  exchangeCodeOnExternalResource,
} from '../helpers/external-mcp-client-helpers'

const REALM_ID = 'admin'
const REDIRECT_URI = 'https://example.com/oauth/callback'
const RESOURCE_URI = EXT_MCP_LOCAL_RESOURCE_URI

test.describe('[Realm Admin][External MCP] US-MSA-001/002: whitelist management', () => {
  let adminApi: APIRequestContext
  let settingsPage: SettingsPage
  let clientId: string

  test.beforeEach(async ({ page, demoLogger }) => {
    await verifyTestEnvironment(page, {
      requiredRealms: [REALM_ID],
      requiredUsers: ['admin@cas.com'],
    })
    adminApi = await createAdminApiContext(page, demoLogger, REALM_ID)
    settingsPage = new SettingsPage(page, demoLogger, REALM_ID)
    const app = await seedOAuthClientApp(adminApi, REALM_ID, {
      appName: `Whitelist UI Demo ${Date.now()}`,
      redirectUris: [REDIRECT_URI],
    })
    clientId = app.clientId
  })

  test.afterEach(async () => {
    await cleanupExternalMcpWhitelistByUri(adminApi, RESOURCE_URI).catch((error) => {
      console.error('[cleanup] whitelist cleanup failed:', error)
    })
    await adminApi.dispose().catch(() => undefined)
  })

  async function authorizeProbe(scope?: string) {
    const pkce = generatePKCEPair()
    return oauthAuthorize(BASE_URL, REALM_ID, {
      client_id: clientId,
      redirect_uri: REDIRECT_URI,
      state: crypto.randomUUID(),
      code_challenge: pkce.code_challenge,
      ...(scope !== undefined ? { scope } : {}),
      resource: RESOURCE_URI,
    })
  }

  async function expectProbeError(scope: string | undefined, error: string): Promise<void> {
    const probe = await authorizeProbe(scope)
    expect(probe.status).toBe(302)
    expect(probe.redirectLocation).toContain(`error=${error}`)
  }

  test('US-MSA-001 S1 + US-MSA-002 S3: entry lifecycle — create, edit, delete with confirmation', async ({ page }) => {
    await settingsPage.gotoDirect()
    await settingsPage.switchToExternalMcpTab()

    await test.step('Create an entry with scopes typed one by one', async () => {
      await settingsPage.createExternalMcpResource({
        resourceUri: RESOURCE_URI,
        displayName: 'Lifecycle Demo Server',
        scopes: ['notes:read', 'notes:write'],
      })
      await settingsPage.expectExternalMcpRowVisible(RESOURCE_URI)
    })

    await test.step('Edit scopes through the dialog (URI immutable)', async () => {
      await settingsPage.editExternalMcpResource(RESOURCE_URI, {
        displayName: 'Lifecycle Demo Server (renamed)',
        removeScopes: ['notes:write'],
        addScopes: ['calendar:read'],
      })
      await settingsPage.expectExternalMcpRowVisible(RESOURCE_URI)
    })

    await test.step('Delete requires confirmation and removes the row', async () => {
      await settingsPage.externalMcpRow(RESOURCE_URI).getByTestId(/external-mcp-row-.*-delete-button/).click()
      await expect(page.getByTestId('delete-confirmation-dialog')).toBeVisible()
      await page.getByTestId('cancel-delete-button').click()
      await settingsPage.expectExternalMcpRowVisible(RESOURCE_URI)

      await settingsPage.deleteExternalMcpResource(RESOURCE_URI)
    })
  })

  test('US-MSA-001 S3: non-https and duplicate URIs are rejected inline, list unchanged', async ({ page }) => {
    await seedExternalMcpWhitelistEntry(adminApi, REALM_ID, {
      resourceUri: RESOURCE_URI,
      displayName: 'Existing Entry',
      scopes: ['notes:read'],
    })

    await settingsPage.gotoDirect()
    await settingsPage.switchToExternalMcpTab()
    await settingsPage.expectExternalMcpRowVisible(RESOURCE_URI)

    async function expectInlineCreateError(uri: string, displayName: string): Promise<void> {
      await settingsPage.smartClick(settingsPage.externalMcpCreateButton)
      await expect(settingsPage.externalMcpDialog).toBeVisible({ timeout: 10_000 })
      await settingsPage.externalMcpUriInput.fill(uri)
      await settingsPage.externalMcpDisplayNameInput.fill(displayName)
      await settingsPage.smartClick(settingsPage.externalMcpSubmitButton)
      await expect(settingsPage.externalMcpDialog.locator('p[role="alert"]').first()).toBeVisible({ timeout: 10_000 })
      await expect(settingsPage.externalMcpDialog).toBeVisible()
      await page.getByTestId('external-mcp-cancel-button').click()
      await expect(settingsPage.externalMcpDialog).not.toBeVisible()
    }

    await test.step('Non-https URI shows a field error and no entry is created', async () => {
      await expectInlineCreateError('http://insecure.example.com/external-mcp', 'Insecure Server')
    })

    await test.step('Duplicate URI shows a field error', async () => {
      await expectInlineCreateError(RESOURCE_URI, 'Duplicate Server')
    })

    await expect(settingsPage.externalMcpList.getByTestId('external-mcp-row-uri')).toHaveCount(1)
  })

  test('US-MSA-001 S2: an empty scope list saves and yields the strictest grant', async () => {
    await settingsPage.gotoDirect()
    await settingsPage.switchToExternalMcpTab()

    await test.step('Save without any scope', async () => {
      await settingsPage.createExternalMcpResource({
        resourceUri: RESOURCE_URI,
        displayName: 'No-Scopes Server',
      })
      await settingsPage.expectExternalMcpRowVisible(RESOURCE_URI)
    })

    await test.step('Any scope-carrying authorize is refused (invalid_scope)', async () => {
      await expectProbeError('notes:read', 'invalid_scope')
    })

    // US-MSA-001 S2 pins "with or without a permitted scope": a scope-less
    // authorize against an entry that declares none is equally refused —
    // an empty list is the strictest, nothing is authorizable.
    await test.step('Scope-less authorize is also refused (invalid_scope)', async () => {
      await expectProbeError(undefined, 'invalid_scope')
    })
  })

  test('US-MSA-002 S1/S2: disable cuts new authorizations and refresh; re-enable does not restore', async ({ page, demoLogger }) => {
    await seedExternalMcpWhitelistEntry(adminApi, REALM_ID, {
      resourceUri: RESOURCE_URI,
      displayName: 'Toggle Demo Server',
      scopes: ['notes:read'],
    })

    const flow = await authorizeOnExternalResource({
      page,
      realmId: REALM_ID,
      clientId,
      redirectUri: REDIRECT_URI,
      credentials: DEMO_USERS.user1,
      resource: RESOURCE_URI,
      scope: 'notes:read',
    })
    const tokens = await exchangeCodeOnExternalResource({
      realmId: REALM_ID,
      clientId,
      redirectUri: REDIRECT_URI,
      authCode: flow.authCode,
      pkce: flow.pkce,
      resource: RESOURCE_URI,
    })

    await test.step('Admin disables the entry — direct switch, inline hint, no dialog', async () => {
      // Return to app origin before clearing storage (previous step ended on blocked callback).
      await page.goto(`${BASE_URL}/${REALM_ID}/auth/login`, { waitUntil: 'domcontentloaded' }).catch(() => undefined)
      await clearSessionData(page)
      await loginAsAdmin(page, { realmId: REALM_ID, forceRelogin: true })
      settingsPage = new SettingsPage(page, demoLogger, REALM_ID)
      await settingsPage.gotoDirect()
      await settingsPage.switchToExternalMcpTab()

      await settingsPage.toggleExternalMcpEnabled(RESOURCE_URI)
      await expect(page.getByTestId('delete-confirmation-dialog')).toHaveCount(0)
      await settingsPage.expectExternalMcpRowVisible(RESOURCE_URI)
      await settingsPage.expectExternalMcpEnabled(RESOURCE_URI, false)
    })

    await test.step('New authorizations and refresh are refused while disabled', async () => {
      await expectProbeError('notes:read', 'invalid_target')
      const refreshed = await refreshOnExternalResource({
        realmId: REALM_ID,
        clientId,
        refreshToken: tokens.refresh_token,
        resource: RESOURCE_URI,
      })
      expect(refreshed.ok).toBe(false)
      expect(refreshed.error).toBe('invalid_target')
    })

    await test.step('Re-enable allows NEW authorizations but not the old grant', async () => {
      await settingsPage.toggleExternalMcpEnabled(RESOURCE_URI)
      await settingsPage.expectExternalMcpEnabled(RESOURCE_URI, true)

      const probe = await authorizeProbe('notes:read')
      expect(probe.status).toBe(302)
      expect(probe.redirectLocation).toContain(`/${REALM_ID}/auth/consent`)

      const refreshed = await refreshOnExternalResource({
        realmId: REALM_ID,
        clientId,
        refreshToken: tokens.refresh_token,
        resource: RESOURCE_URI,
      })
      expect(refreshed.ok).toBe(false)
      expect(refreshed.error).toBe('invalid_grant')
    })
  })

  test('US-MSA-001 S4: without settings permission the block is unreachable', async ({ page }) => {
    await loginWithCredentials(page, {
      realmId: REALM_ID,
      email: DEMO_USERS.user1.email,
      password: DEMO_USERS.user1.password,
      waitNavigation: false,
      dismissOnboarding: false,
    })
    await page.goto(`${BASE_URL}/${REALM_ID}/manage/settings`, { waitUntil: 'domcontentloaded' })
    await expect(page.getByTestId('external-mcp-tab')).toHaveCount(0, { timeout: 10_000 })
    await expect(page.getByTestId('external-mcp-resources-panel')).toHaveCount(0)
  })

  test('US-MSA-001 S5: scope edits take effect on the next authorize probe', async () => {
    await seedExternalMcpWhitelistEntry(adminApi, REALM_ID, {
      resourceUri: RESOURCE_URI,
      displayName: 'Scope Edit Demo Server',
      scopes: ['notes:read'],
    })

    await settingsPage.gotoDirect()
    await settingsPage.switchToExternalMcpTab()

    await test.step('Baseline: notes:read is grantable', async () => {
      const probe = await authorizeProbe('notes:read')
      expect(probe.status).toBe(302)
      expect(probe.redirectLocation).toContain(`/${REALM_ID}/auth/consent`)
    })

    await test.step('Edit the entry scope list via the UI', async () => {
      await settingsPage.editExternalMcpResource(RESOURCE_URI, {
        removeScopes: ['notes:read'],
        addScopes: ['calendar:read'],
      })
    })

    await test.step('The new list decides: old scope refused, new scope grantable', async () => {
      await expectProbeError('notes:read', 'invalid_scope')
      const probe = await authorizeProbe('calendar:read')
      expect(probe.status).toBe(302)
      expect(probe.redirectLocation).toContain(`/${REALM_ID}/auth/consent`)
    })
  })
})
