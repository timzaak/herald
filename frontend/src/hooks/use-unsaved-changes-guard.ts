import { useRef } from 'react'
import { useBlocker } from '@tanstack/react-router'

/**
 * Intercepts in-app navigation (useBlocker) and page refresh/close
 * (beforeunload) while dirty. Renders nothing — pair with
 * <UnsavedChangesGuardDialog blocker={...} />. Pass a getter when the dirty
 * condition reads refs that change without a re-render (e.g. a justSaved ref
 * set right before the post-save navigate); it is evaluated lazily.
 */
export function useUnsavedChangesGuard(isDirty: boolean | (() => boolean)) {
  const isDirtyNow = () => (typeof isDirty === 'function' ? isDirty() : isDirty)
  return useBlocker({
    shouldBlockFn: () => isDirtyNow(),
    enableBeforeUnload: () => isDirtyNow(),
    withResolver: true,
  })
}

/**
 * Form-page variant with the just-saved escape hatch: onSuccess calls
 * markSaved() right before the post-save programmatic navigate, so the
 * guard does not block that exit while the form is still dirty.
 */
export function useFormExitGuard(isDirty: () => boolean) {
  const justSavedRef = useRef(false)
  const blocker = useUnsavedChangesGuard(() => isDirty() && !justSavedRef.current)
  return {
    blocker,
    markSaved: () => {
      justSavedRef.current = true
    },
  }
}
