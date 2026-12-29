import {
  createContext,
  useContext,
  useState,
  useEffect,
  useCallback,
  Fragment,
  type ReactNode,
} from 'react'
import { setLocale, baseLocale, locales, type Locale } from '@/paraglide/runtime'
import { useAuthStore } from '@/stores/auth-store'
import { syncAccountLocale } from '@/lib/locale-sync'

type LocaleContextValue = {
  locale: Locale
  switchLocale: (newLocale: Locale) => void
}

const LocaleContext = createContext<LocaleContextValue | null>(null)

function detectBrowserLocale(): string {
  const browserLang = navigator.language
  if (browserLang.startsWith('zh')) {
    return 'zh-CN'
  }
  return baseLocale
}

// localStorage > browser detection > baseLocale, validated against supported locales.
function resolveInitialLocale(): Locale {
  const stored = localStorage.getItem('herald-locale')
  if (stored && locales.includes(stored as Locale)) {
    return stored as Locale
  }
  const detected = detectBrowserLocale()
  if (locales.includes(detected as Locale)) {
    return detected as Locale
  }
  return baseLocale
}

export function LocaleProvider({ children }: { children: ReactNode }) {
  const [locale, setLocalState] = useState<Locale>(resolveInitialLocale)

  useEffect(() => {
    setLocale(locale, { reload: false })
    // WCAG 3.1.1: keep <html lang> in sync so screen readers switch language rules.
    document.documentElement.lang = locale
  }, [locale])

  const switchLocale = useCallback(
    (newLocale: Locale) => {
      if (!locales.includes(newLocale)) return
      if (newLocale === locale) return
      // No reload/re-navigate on switch (PRD i18n §6); key={locale} remounts the tree
      // so every m.* call site re-evaluates (context consumers alone would not).
      setLocale(newLocale, { reload: false })
      setLocalState(newLocale)
      // US-I18N-004: an explicit signed-in switch is a preferred-language
      // statement — mirror it to account.locale. Only this callback syncs;
      // the mount-effect setLocale restores a prior choice (restore syncs it).
      if (useAuthStore.getState().isAuthenticated) {
        void syncAccountLocale(newLocale)
      }
    },
    [locale]
  )

  return (
    <LocaleContext.Provider value={{ locale, switchLocale }}>
      <Fragment key={locale}>{children}</Fragment>
    </LocaleContext.Provider>
  )
}

// eslint-disable-next-line react-refresh/only-export-components
export function useLocale(): LocaleContextValue {
  const ctx = useContext(LocaleContext)
  if (!ctx) {
    throw new Error('useLocale must be used within a LocaleProvider')
  }
  return ctx
}

// Non-throwing variant for optional chrome (returns null without a provider);
// i18n-driving UI must keep useLocale so a missing provider stays a loud failure.
// eslint-disable-next-line react-refresh/only-export-components
export function useOptionalLocale(): LocaleContextValue | null {
  return useContext(LocaleContext)
}
