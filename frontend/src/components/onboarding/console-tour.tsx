import { useCallback, useEffect, useRef } from 'react'
import { driver, type Driver } from 'driver.js'
import 'driver.js/dist/driver.css'
import './console-tour.css'
import { m } from '@/paraglide/messages'

/** Class hook used to re-skin the driver.js popover with the console tokens. */
const ONBOARDING_POPOVER_CLASS = 'herald-onboarding-popover'

// Anchors mount after the tour does (lazy sections, sidebar auto-expand); poll budget before dropping missing steps.
const ANCHOR_POLL_INTERVAL_MS = 150
const ANCHOR_POLL_TIMEOUT_MS = 3000

export interface ConsoleTourStep {
  /** data-testid of the anchor element; the step is dropped when absent. */
  testId: string
  /**
   * Sidebar group header testid whose submenu must be open; a closed group is
   * clicked open once, an open group is never clicked (toggling would collapse it).
   */
  expandTestId?: string
  title: string
  description: string
}

interface ConsoleTourProps {
  steps: ConsoleTourStep[]
  pathname: string
  onFinish: () => void
  /** Torn down without the user finishing (route change): no completion. */
  onCancel: () => void
}

/**
 * Late anchors are awaited up to the poll budget; still-missing steps (permission-filtered
 * menus) are silently dropped. In-layout navigation cancels the run instead of
 * leaving the popover floating over detached elements.
 */
export function ConsoleTour({ steps, pathname, onFinish, onCancel }: ConsoleTourProps) {
  const finishedRef = useRef(false)
  const finishOnce = useCallback(() => {
    if (finishedRef.current) return
    finishedRef.current = true
    onFinish()
  }, [onFinish])
  const cancelOnce = useCallback(() => {
    if (finishedRef.current) return
    finishedRef.current = true
    onCancel()
  }, [onCancel])

  // The route-change effect tears the run down; the mount effect owns `disposed`.
  const teardownRef = useRef<() => void>(() => {})
  const startPathnameRef = useRef(pathname)

  // StrictMode double-mounts the effect; click each group header at most once per
  // component lifetime so a collapsed group isn't toggled open and shut.
  const expandedGroupsRef = useRef<Set<string>>(new Set())

  useEffect(() => {
    let disposed = false
    let driverObj: Driver | null = null
    let timer: number | null = null

    // Anchor only visible elements (below md the desktop sidebar is hidden and
    // driver.js would highlight invisible controls); jsdom lacks
    // checkVisibility, so environments without it fall back to existence.
    const findVisible = (testId: string): HTMLElement | undefined =>
      [...document.querySelectorAll<HTMLElement>(`[data-testid="${testId}"]`)].find((el) =>
        typeof el.checkVisibility === 'function' ? el.checkVisibility() : true
      )

    const availableSteps = () => steps.filter((step) => findVisible(step.testId))

    // Expand collapsed groups the tour anchors into (toggling never navigates).
    const expandCollapsedGroups = () => {
      for (const step of steps) {
        const groupId = step.expandTestId
        if (!groupId || expandedGroupsRef.current.has(groupId)) continue
        expandedGroupsRef.current.add(groupId)
        if (findVisible(step.testId)) continue
        const header = findVisible(groupId)
        if (header?.getAttribute('aria-expanded') === 'true') continue
        header?.click()
      }
    }

    expandCollapsedGroups()

    const launch = () => {
      const available = availableSteps()
      if (available.length === 0) {
        finishOnce()
        return
      }
      try {
        driverObj = driver({
          popoverClass: ONBOARDING_POPOVER_CLASS,
          nextBtnText: m['onboarding.tour_next'](),
          prevBtnText: m['onboarding.tour_prev'](),
          doneBtnText: m['onboarding.tour_done'](),
          // User-driven teardown reports once; component-initiated teardowns stay silent.
          onDestroyed: () => {
            if (!disposed) finishOnce()
          },
          steps: available.map((step) => ({
            element: `[data-testid="${step.testId}"]`,
            popover: { title: step.title, description: step.description },
          })),
        })
        driverObj.drive()
      } catch {
        // driver.js init failure degrades to "tour over", never breaks the console.
        finishOnce()
      }
    }

    const teardownTimer = () => {
      if (timer === null) return
      window.clearInterval(timer)
      timer = null
    }

    if (availableSteps().length === steps.length) {
      launch()
    } else {
      const deadline = Date.now() + ANCHOR_POLL_TIMEOUT_MS
      timer = window.setInterval(() => {
        if (availableSteps().length < steps.length && Date.now() < deadline) return
        teardownTimer()
        launch()
      }, ANCHOR_POLL_INTERVAL_MS)
    }

    teardownRef.current = () => {
      disposed = true
      teardownTimer()
      driverObj?.destroy()
      driverObj = null
    }

    return teardownRef.current
  }, [steps, finishOnce])

  useEffect(() => {
    if (pathname === startPathnameRef.current) return
    startPathnameRef.current = pathname
    teardownRef.current()
    cancelOnce()
  }, [pathname, cancelOnce])

  return null
}
