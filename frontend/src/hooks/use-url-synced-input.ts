import { useEffect, useState } from 'react'
import type { Dispatch, SetStateAction } from 'react'
import { useDebounce } from '@/hooks/use-debounce'

/**
 * Input state for a URL-driven filter box. The box LEADS the URL while the
 * user types (debounced commit, empty → filter removed); external `urlValue`
 * changes (deep link, back/forward) are followed by adjusting state during
 * render (React-documented pattern) — skipped mid-edit so a debounced
 * round-trip never clobbers uncommitted keystrokes.
 */
export function useUrlSyncedInput(
  urlValue: string,
  onCommit: (value: string | undefined) => void
): [string, Dispatch<SetStateAction<string>>] {
  const [input, setInput] = useState(urlValue)
  const debounced = useDebounce(input, 500)

  const [lastUrlValue, setLastUrlValue] = useState(urlValue)
  if (urlValue !== lastUrlValue) {
    if (input === lastUrlValue) {
      setInput(urlValue)
    }
    setLastUrlValue(urlValue)
  }

  useEffect(() => {
    if (debounced !== urlValue) {
      onCommit(debounced || undefined)
    }
  }, [debounced, urlValue, onCommit])

  return [input, setInput]
}
