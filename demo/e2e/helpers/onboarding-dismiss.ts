
import { expect, type Page } from '@playwright/test'
import { SELECTORS } from '../selectors'

// 模态弹窗会遮蔽控制台并拦截点击，登录助手默认立即关闭（US-OG-003）；引导类 demo 用 dismissOnboarding: false 保留断言。
export async function dismissOnboardingWelcomeDialogIfPresent(page: Page): Promise<void> {
  // Fast path: a completed marker means the dialog can never mount — skip the 5s wait (marker survives UI logout).
  // parse failure falls through to the wait below unchanged.
  const alreadyCompleted = await page
    .evaluate(() => {
      try {
        const raw = window.localStorage.getItem('auth-storage')
        if (!raw) return false
        const state = JSON.parse(raw)?.state
        if (!state?.realmId || !state?.user?.id) return false
        return (
          window.localStorage.getItem(`herald.onboarding.${state.realmId}.${state.user.id}`) ===
          'completed'
        )
      } catch {
        return false
      }
    })
    .catch(() => false)
  if (alreadyCompleted) return

  const dialog = page.locator(SELECTORS.onboarding.welcomeDialog)
  try {
    await dialog.waitFor({ state: 'visible', timeout: 5000 })
  } catch {
    // 本上下文无引导（已有完成标记或存储不可用）：无事可做
    return
  }
  await page.locator(SELECTORS.onboarding.welcomeDismissButton).click()
  await expect(dialog).toBeHidden()
  console.log('[Auth] 已关闭首登引导欢迎弹窗')
}
