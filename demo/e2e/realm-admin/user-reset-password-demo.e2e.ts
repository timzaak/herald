import { APIRequestContext } from '@playwright/test'
import { test, expect, cleanupTestData } from '../fixtures/demo-page.fixtures'
import { createBearerApiContext } from '../helpers/auth'
import type { LoginPage } from '../pages/login-page'

const TEST_REALM = 'admin'

const testUserEmailFor = (testStartTime: number) =>
  `reset-pw-${testStartTime}@demo.com`

function backendBaseUrl(): string {
  return (
    process.env.API_BASE_URL ||
    process.env.BASE_URL?.replace(/:\d+$/, ':8080') ||
    'http://localhost:8080'
  )
}

async function findUserIdByEmail(
  apiContext: APIRequestContext,
  email: string
): Promise<string> {
  const url = `${backendBaseUrl()}/api/users?email=${encodeURIComponent(email)}`
  const response = await apiContext.get(url)
  if (!response.ok()) {
    // Non-200 here is unexpected; surface it rather than silently returning ''.
    const body = await response.text().catch(() => '<unreadable>')
    throw new Error(
      `findUserIdByEmail: list users failed (HTTP ${response.status()}): ${body}`
    )
  }
  const body = await response.json()
  const items = (body?.items ?? []) as Array<{ id: string; email: string }>
  const match = items.find((u) => u.email === email)
  return match?.id ?? ''
}

async function deleteExistingUser(
  apiContext: APIRequestContext,
  email: string
): Promise<void> {
  try {
    const userId = await findUserIdByEmail(apiContext, email)
    if (!userId) {
      return
    }
    const url = `${backendBaseUrl()}/api/users/${userId}`
    const response = await apiContext.delete(url)
    if (response.status() >= 400 && response.status() !== 404) {
      const body = await response.text().catch(() => '<unreadable>')
      console.warn(
        `[reset-pw setup] delete existing user ${email} (${userId}) ` +
          `returned HTTP ${response.status()}: ${body}`
      )
    } else {
      console.log(`[reset-pw setup] deleted stale user ${email} (${userId})`)
    }
  } catch (error) {
    console.warn(`[reset-pw setup] deleteExistingUser error (non-fatal):`, error)
  }
}

async function deleteExistingUserAsAdmin(
  loginPage: LoginPage,
  email: string
): Promise<void> {
  const apiContext = await createBearerApiContext(loginPage.getAccessToken())
  try {
    await deleteExistingUser(apiContext, email)
  } finally {
    await apiContext.dispose().catch(() => {})
  }
}

test.describe('[ResetPassword] Admin resets user password', () => {
  test.afterEach(async ({ usersPage, loginPage, testStartTime }) => {
    // Prefer targeted API cleanup by id (the generic timestamp-based
    // cleanupTestData only clears subscription plans, not users, so users
    // survived across runs). Delete the specific test user this run created
    // (same per-test email derived from testStartTime the test used), then
    // run the shared cleanup for any other test data.
    await deleteExistingUserAsAdmin(
      loginPage,
      testUserEmailFor(testStartTime)
    ).catch((error) => {
      console.warn('[reset-pw afterEach] cleanup error (non-fatal):', error)
    })

    await cleanupTestData(usersPage.page, TEST_REALM, {
      timestamp: testStartTime,
      keepUsers: [],
    })
  })

  test('should reset password and show new password in result dialog', async ({
    usersPage,
    loginPage,
    testStartTime,
  }) => {
    // Per-test unique email: no collision with the cancel-path case below or
    // with any previous run, even if a cleanup failed.
    const testUserEmail = testUserEmailFor(testStartTime)

    await test.step('Given a test user exists', async () => {
      // Idempotent: clear any stale user from a previous run before creating.
      await deleteExistingUserAsAdmin(loginPage, testUserEmail)
      await usersPage.createUser({
        email: testUserEmail,
        password: 'TestPass123!',
        nickname: 'resetpw',
      })
      await expect(usersPage.findUserRow(testUserEmail)).toBeVisible()
    })

    let newPassword = ''
    await test.step('When admin clicks Reset Password and confirms', async () => {
      await usersPage.clickResetPassword(testUserEmail)

      await expect(usersPage.resetPasswordConfirmDialog).toBeVisible()

      await usersPage.confirmResetPassword()
    })

    await test.step('Then result dialog shows new password', async () => {
      await expect(usersPage.resetPasswordResultDialog).toBeVisible()

      newPassword = await usersPage.waitForResetPasswordResult()

      // Password should be non-empty and at least 16 chars (backend generates 16-char passwords)
      expect(newPassword.length).toBeGreaterThanOrEqual(16)
      expect(newPassword).toMatch(/[A-Z]/)     // has uppercase
      expect(newPassword).toMatch(/[a-z]/)     // has lowercase
      expect(newPassword).toMatch(/[0-9]/)     // has digit
      expect(newPassword).toMatch(/[!@#$%^&*]/) // has special
    })

    await test.step('And admin can copy the password', async () => {
      await usersPage.copyPassword()

      await expect(usersPage.resetPasswordCopyButton).toHaveText(/Copied/)
    })

    await test.step('And admin can close the result dialog', async () => {
      await usersPage.closeResetPasswordResult()
      await expect(usersPage.resetPasswordResultDialog).toBeHidden()
    })
  })

  test('should cancel reset password without changing password', async ({
    usersPage,
    loginPage,
    testStartTime,
  }) => {
    // Per-test unique email: no collision with the reset-path case above or
    // with any previous run, even if a cleanup failed.
    const testUserEmail = testUserEmailFor(testStartTime)

    await test.step('Given a test user exists', async () => {
      // Idempotent: clear any stale user from a previous run before creating.
      await deleteExistingUserAsAdmin(loginPage, testUserEmail)
      await usersPage.createUser({
        email: testUserEmail,
        password: 'TestPass123!',
        nickname: 'cancel-reset',
      })
      await expect(usersPage.findUserRow(testUserEmail)).toBeVisible()
    })

    await test.step('When admin clicks Reset Password then cancels', async () => {
      await usersPage.clickResetPassword(testUserEmail)
      await expect(usersPage.resetPasswordConfirmDialog).toBeVisible()

      // Cancel by pressing Escape (AlertDialog supports Escape to dismiss)
      await usersPage.page.keyboard.press('Escape')
    })

    await test.step('Then confirmation dialog closes without result dialog', async () => {
      await expect(usersPage.resetPasswordConfirmDialog).toBeHidden()
      // Result dialog should NOT appear
      await expect(usersPage.resetPasswordResultDialog).toBeHidden()
    })
  })
})
