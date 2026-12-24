import { useState, useEffect, useCallback } from 'react'

/**
 * Default auto-hide duration for secrets visibility (5 seconds)
 * Balances usability (time to read/cop) with security (limits exposure)
 */
const DEFAULT_AUTO_HIDE_MS = 5000

export function useSecretVisibility(autoHideMs = DEFAULT_AUTO_HIDE_MS) {
  const [showSecrets, setShowSecrets] = useState(false)
  const [autoHideTimer, setAutoHideTimer] = useState<ReturnType<typeof setTimeout> | null>(null)

  const handleShowSecrets = useCallback(() => {
    setShowSecrets(true)

    if (autoHideTimer) {
      clearTimeout(autoHideTimer)
    }

    const timer = setTimeout(() => {
      setShowSecrets(false)
    }, autoHideMs)

    setAutoHideTimer(timer)
  }, [autoHideTimer, autoHideMs])

  const handleHideSecrets = useCallback(() => {
    setShowSecrets(false)
    if (autoHideTimer) {
      clearTimeout(autoHideTimer)
      setAutoHideTimer(null)
    }
  }, [autoHideTimer])

  useEffect(() => {
    return () => {
      if (autoHideTimer) {
        clearTimeout(autoHideTimer)
      }
    }
  }, [autoHideTimer])

  return {
    showSecrets,
    handleShowSecrets,
    handleHideSecrets,
  }
}
