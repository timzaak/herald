/**
 * Unsaved-changes guard (UX-06): an in-memory router with two routes drives
 * the real useBlocker. A dirty form must produce a confirm before in-app
 * navigation; staying keeps the user on the page, leaving proceeds.
 *
 * beforeunload 局限：jsdom 的内存路由不注册原生 beforeunload 监听（仅
 * createBrowserHistory 注册），且浏览器离开提示本身无法在 jsdom 中呈现，
 * 因此刷新拦截只由 hook 的 enableBeforeUnload 配置覆盖，不在本测试断言。
 */
import { describe, it, expect } from 'vitest'
import { render, screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { Suspense, useState } from 'react'
import {
  createRouter,
  createMemoryHistory,
  RouterProvider,
  createRootRoute,
  createRoute,
  Outlet,
  Link,
} from '@tanstack/react-router'
import { useUnsavedChangesGuard } from '../use-unsaved-changes-guard'
import { UnsavedChangesGuardDialog } from '@/components/shared'

function GuardedPage() {
  const [dirty, setDirty] = useState(false)
  const blocker = useUnsavedChangesGuard(() => dirty)
  return (
    <div data-testid="guarded-page">
      <button data-testid="simulate-edit" onClick={() => setDirty(true)}>
        edit
      </button>
      <Link to="/other" data-testid="navigate-other">
        go other
      </Link>
      <div data-testid="page-marker">guarded</div>
      <UnsavedChangesGuardDialog blocker={blocker} />
    </div>
  )
}

function OtherPage() {
  return <div data-testid="other-page">other</div>
}

function renderGuardedRouter() {
  const rootRoute = createRootRoute({ component: () => <Outlet /> })
  const guardedRoute = createRoute({
    getParentRoute: () => rootRoute,
    path: '/form',
    component: GuardedPage,
  })
  const otherRoute = createRoute({
    getParentRoute: () => rootRoute,
    path: '/other',
    component: OtherPage,
  })
  const router = createRouter({
    routeTree: rootRoute.addChildren([guardedRoute, otherRoute]),
    history: createMemoryHistory({ initialEntries: ['/form'] }),
  })
  return render(
    <Suspense fallback={<div data-testid="router-loading">loading</div>}>
      <RouterProvider router={router} />
    </Suspense>
  )
}

const user = userEvent.setup({ delay: null })

describe('useUnsavedChangesGuard + UnsavedChangesGuardDialog（UX-06）', () => {
  it('GIVEN 表单未修改 WHEN 点击侧边栏导航 THEN 直接离开，不出现确认', async () => {
    renderGuardedRouter()
    await screen.findByTestId('page-marker')

    await user.click(screen.getByTestId('navigate-other'))

    await waitFor(() => expect(screen.getByTestId('other-page')).toBeInTheDocument())
    expect(screen.queryByTestId('unsaved-changes-dialog')).not.toBeInTheDocument()
  })

  it('GIVEN 表单已修改 WHEN 导航离开 THEN 出现确认；继续编辑则留在页面', async () => {
    renderGuardedRouter()
    await screen.findByTestId('page-marker')

    await user.click(screen.getByTestId('simulate-edit'))
    await user.click(screen.getByTestId('navigate-other'))

    expect(await screen.findByTestId('unsaved-changes-dialog')).toBeInTheDocument()
    expect(screen.getByTestId('page-marker')).toBeInTheDocument()

    await user.click(screen.getByTestId('unsaved-changes-stay-button'))

    await waitFor(() =>
      expect(screen.queryByTestId('unsaved-changes-dialog')).not.toBeInTheDocument()
    )
    expect(screen.getByTestId('page-marker')).toBeInTheDocument()
    expect(screen.queryByTestId('other-page')).not.toBeInTheDocument()
  })

  it('GIVEN 表单已修改 WHEN 确认放弃 THEN 放行导航且表单页卸载', async () => {
    renderGuardedRouter()
    await screen.findByTestId('page-marker')

    await user.click(screen.getByTestId('simulate-edit'))
    await user.click(screen.getByTestId('navigate-other'))
    await screen.findByTestId('unsaved-changes-dialog')

    await user.click(screen.getByTestId('unsaved-changes-leave-button'))

    await waitFor(() => expect(screen.getByTestId('other-page')).toBeInTheDocument())
    expect(screen.queryByTestId('page-marker')).not.toBeInTheDocument()
  })
})
