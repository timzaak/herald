// US-RA-021 scenarios 1-3 - Forbidden status revokes ALL of the user's active sessions immediately.
// user-edit-status-select never renders (forwarded to Radix Select.Root) - click the dialog's only
// [data-slot="select-trigger"].

import { test, expect, cleanupTestData } from '../fixtures/demo-page.fixtures'
import type { Browser } from '@playwright/test'
import {
  createTargetUserSession,
  createAdminBearerContext,
  assertContextUnauthorized,
  type TargetUserSession,
} from './user-sessions-management-demo.e2e'

// ─── Shared constants ────────────────────────────────────────────────────────

const ADMIN_REALM = 'admin'

/** Dedicated admin-realm target user for US-RA-021 scenarios 1/2/3. */
const FORBIDDEN_USER_EMAIL = 'forbidden-test@demo.com'
const FORBIDDEN_USER_PASSWORD = 'TestPass123!'

const STATUS_NORMAL = 'normal' as const
const STATUS_FORBIDDEN = 'forbidden' as const

// ─── Backend base URL (local copy — the sibling sessions demo does not export backendBaseUrl) ───
//
// The sibling `user-sessions-management-demo.e2e.ts` keeps `backendBaseUrl()`
// as a module-local (non-exported) helper. We duplicate it here rather than
// mutate that file's shared infrastructure. The resolution mirrors it and
// helpers/diagnostics/api-validator.ts exactly.

function backendBaseUrl(): string {
  return (
    process.env.API_BASE_URL ||
    process.env.BASE_URL?.replace(/:\d+$/, ':8080') ||
    'http://localhost:8080'
  )
}

// ─── Protected-call helper (local to this file) ──────────────────────────────

async function protectedStatus(
  t: TargetUserSession,
  realmId: string
): Promise<number> {
  const res = await t.context.request.get(
    `${backendBaseUrl()}/api/auth/status`,
    { headers: { Authorization: `Bearer ${t.accessToken}` } }
  )
  return res.status()
}

// ─── Tests ───────────────────────────────────────────────────────────────────

const createdSessions: TargetUserSession[] = []

test.describe('[US-RA-021] Forbidden status linkage revokes all sessions', () => {
  test.afterEach(async ({ usersPage, page, browser }) => {
    for (const t of createdSessions) {
      await t.context.close().catch((error) => {
        console.warn('[user-forbidden afterEach] context close error:', error)
      })
    }
    createdSessions.length = 0

    // Best-effort delete of the dedicated target user (non-fatal). The
    // user-API delete is gated on `Authorization: Bearer`, which
    // `page.request.*` cannot supply (token is SPA in-memory only); build a
    // one-shot admin Bearer context from `browser` instead.
    await deleteExistingUser(browser, FORBIDDEN_USER_EMAIL).catch((error) =>
      console.warn('[user-forbidden afterEach] user cleanup:', error)
    )

    // Shared cleanup for any other stray test data in the admin realm.
    await cleanupTestData(page, ADMIN_REALM, { keepUsers: [] }).catch((error) =>
      console.warn('[user-forbidden afterEach] cleanupTestData:', error)
    )
  })

  test('[US-RA-021 S1] setting status to Forbidden revokes all sessions immediately', async ({
    usersPage,
    page,
    browser,
  }) => {
    await test.step('Given the target user has an active session', async () => {
      const session = await createTargetUserSession(
        browser,
        ADMIN_REALM,
        FORBIDDEN_USER_EMAIL,
        FORBIDDEN_USER_PASSWORD,
        page
      )
      createdSessions.push(session)
    })
    const t = createdSessions[0]!

    // Persistent precondition: the target user's protected call SUCCEEDS
    // before any mutation. This guards against a false pass where the session
    // was never valid in the first place.
    await test.step('Then the protected call initially succeeds (200)', async () => {
      expect(await protectedStatus(t, ADMIN_REALM)).toBe(200)
    })

    await test.step('When admin sets the user status to Forbidden', async () => {
      await usersPage.clickEditUser(FORBIDDEN_USER_EMAIL)

      // No field changes other than the status Select, so no form fill is
      // needed; the status Select is driven via its Radix trigger + data-value
      // option so the choice is locale-independent (see selectUserStatus).
      await selectUserStatus(usersPage, STATUS_FORBIDDEN)

      await usersPage.submitEditUserForm()
    })

    // Primary persistent assertion (NOT a toast): the same protected call now
    // returns 401 — the load-bearing revoke-effect verdict.
    await test.step('Then the protected call returns 401 (sessions revoked)', async () => {
      await assertContextUnauthorized(t, ADMIN_REALM)
    })

    // Additional persistent assertion (US-RA-021 S1: "此后尝试登录被拒绝"):
    // a fresh login for the now-Forbidden user is rejected. Accept 401 OR 403
    // and record which; do not hard-pin (design §1.1).
    await test.step('Then subsequent login is rejected (401 or 403)', async () => {
      const rel = await t.context.request.post(
        `${backendBaseUrl()}/api/auth/${ADMIN_REALM}/login`,
        {
          data: {
            email: FORBIDDEN_USER_EMAIL,
            password: FORBIDDEN_USER_PASSWORD,
            // (backend/api-auth/src/login.rs:43-46), so the wire field is
            // `clientId`. A snake_case `client_id` key would be dropped by
            // serde, the required field would be missing, and the login would
            // fail 400 BEFORE the Forbidden-status check — masking the
            // 401/403 verdict this step asserts.
            clientId: t.clientAppId,
          },
          headers: { 'content-type': 'application/json' },
        }
      )
      // Forbidden status blocks login (design §1.1). Either 401 or 403 is
      // acceptable depending on the backend's mapping; we assert membership.
      expect([401, 403]).toContain(rel.status())
    })
  })

  test('[US-RA-021 S2] Forbidden combined with other field changes still revokes', async ({
    usersPage,
    page,
    browser,
  }) => {
    await test.step('Given the target user has an active session', async () => {
      const session = await createTargetUserSession(
        browser,
        ADMIN_REALM,
        FORBIDDEN_USER_EMAIL,
        FORBIDDEN_USER_PASSWORD,
        page
      )
      createdSessions.push(session)
    })
    const t = createdSessions[0]!

    await test.step('Then the protected call initially succeeds (200)', async () => {
      expect(await protectedStatus(t, ADMIN_REALM)).toBe(200)
    })

    // Forbidden in the same save. This verifies the linkage fires even when
    // Forbidden is one of several changed fields (design §5.3: condition is
    // `new_status == Forbidden && old_status != Forbidden`).
    await test.step('When admin changes nickname and sets status to Forbidden', async () => {
      await usersPage.clickEditUser(FORBIDDEN_USER_EMAIL)

      await usersPage.fillEditUserForm({ nickname: 'forbidden-renamed' })
      await selectUserStatus(usersPage, STATUS_FORBIDDEN)

      await usersPage.submitEditUserForm()
    })

    // Primary persistent assertion: 401 — sessions revoked despite the
    // nickname also being changed.
    await test.step('Then the protected call returns 401 (sessions revoked)', async () => {
      await assertContextUnauthorized(t, ADMIN_REALM)
    })
  })

  test('[US-RA-021 S3] non-Forbidden status change does NOT revoke sessions', async ({
    usersPage,
    page,
    browser,
  }) => {
    await test.step('Given the target user has an active session', async () => {
      const session = await createTargetUserSession(
        browser,
        ADMIN_REALM,
        FORBIDDEN_USER_EMAIL,
        FORBIDDEN_USER_PASSWORD,
        page
      )
      createdSessions.push(session)
    })
    const t = createdSessions[0]!

    await test.step('Then the protected call initially succeeds (200)', async () => {
      expect(await protectedStatus(t, ADMIN_REALM)).toBe(200)
    })

    await test.step('When admin changes nickname only (status stays Normal)', async () => {
      await usersPage.clickEditUser(FORBIDDEN_USER_EMAIL)

      await usersPage.fillEditUserForm({ nickname: 'still-normal-renamed' })

      await usersPage.submitEditUserForm()
    })

    // Persistent assertion: the session survived the non-Forbidden edit.
    await test.step('Then the session is still valid (200)', async () => {
      expect(await protectedStatus(t, ADMIN_REALM)).toBe(200)
    })

    // Negative-control variant (same test to avoid test-data churn): re-edit
    // the user to a different non-Forbidden status — explicitly setting status
    // back to Normal (value "1") — and confirm the session STILL survives. This
    // proves the revoke linkage is gated on the Forbidden value specifically,
    // not on any status mutation.
    await test.step('When admin explicitly re-sets status to Normal (still non-Forbidden)', async () => {
      await usersPage.clickEditUser(FORBIDDEN_USER_EMAIL)

      await selectUserStatus(usersPage, STATUS_NORMAL)

      await usersPage.submitEditUserForm()
    })

    await test.step('Then the session is still valid (200)', async () => {
      expect(await protectedStatus(t, ADMIN_REALM)).toBe(200)
    })
  })
})

// ─── Local helpers ───────────────────────────────────────────────────────────

async function selectUserStatus(
  usersPage: { page: import('@playwright/test').Page },
  statusCode: string
): Promise<void> {
  const page = usersPage.page
  const editDialog = page.locator('[data-testid="user-edit-dialog"]')

  const trigger = editDialog.locator('[data-slot="select-trigger"]')
  await trigger.click()

  const listbox = page.locator('[data-slot="select-content"]')
  await expect(listbox).toBeVisible({ timeout: 3000 })

  const option = listbox.locator(`[data-value="${statusCode}"]`)
  await option.click()

  await expect(listbox).toBeHidden({ timeout: 3000 })
}

async function deleteExistingUser(
  browser: Browser,
  email: string
): Promise<void> {
  let adminApi
  try {
    adminApi = await createAdminBearerContext(browser, ADMIN_REALM)
  } catch (error) {
    console.warn(
      `[user-forbidden] admin Bearer setup failed (non-fatal):`,
      error
    )
    return
  }
  try {
    try {
      const searchUrl = `${backendBaseUrl()}/api/users?email=${encodeURIComponent(
        email
      )}`
      const searchRes = await adminApi.get(searchUrl)
      if (!searchRes.ok()) {
        const body = await searchRes.text().catch(() => '<unreadable>')
        console.warn(
          `[user-forbidden] user search for ${email} failed ` +
            `(HTTP ${searchRes.status()}): ${body}`
        )
        return
      }
      const searchBody = await searchRes.json()
      const items = (searchBody?.items ?? []) as Array<{
        id: string
        email: string
      }>
      const match = items.find((u) => u.email === email)
      if (!match) {
        return
      }

      const deleteUrl = `${backendBaseUrl()}/api/users/${match.id}`
      const delRes = await adminApi.delete(deleteUrl)
      if (delRes.status() >= 400 && delRes.status() !== 404) {
        const body = await delRes.text().catch(() => '<unreadable>')
        console.warn(
          `[user-forbidden] delete user ${email} (${match.id}) ` +
            `returned HTTP ${delRes.status()}: ${body}`
        )
      }
    } catch (error) {
      console.warn(`[user-forbidden] deleteExistingUser error (non-fatal):`, error)
    }
  } finally {
    await adminApi.dispose().catch(() => {})
  }
}
