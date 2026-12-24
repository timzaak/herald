import { useEffect, useState } from 'react'
import type { CSSProperties } from 'react'
import type { PublicWhiteLabelConfig } from '@/lib/api-generated/types.gen'
import { resolveBrandName } from '@/lib/white-label-brand'
import { BRAND_NAME, BRAND_WEBSITE_URL } from '@/lib/constants'
import { LanguageSwitcher } from '@/components/shared/language-switcher'
import { useOptionalLocale } from '@/components/shared/locale-provider'
import { m } from '@/paraglide/messages'

interface AuthPageWrapperProps {
  children: React.ReactNode
  realmName?: string | null
  /** From `GET /api/public-config/{realmId}`; pure component — callers pass the resolved value. */
  whiteLabel?: PublicWhiteLabelConfig | null
}

/** Only safe gradient prefixes are applied; anything else falls back so a realm value cannot inject arbitrary CSS. */
function isSafeGradient(value: string | null | undefined): value is string {
  if (!value) return false
  const trimmed = value.trim()
  return trimmed.startsWith('linear-gradient(') || trimmed.startsWith('radial-gradient(')
}

/** Hex only: the WCAG warning checker parses hex, and non-hex values could collapse the Tailwind v4 oklch theme. */
const SAFE_COLOR_RE = /^#([0-9a-fA-F]{3,4}|[0-9a-fA-F]{6}|[0-9a-fA-F]{8})$/

function isValidAccentColor(value: string | null | undefined): value is string {
  return Boolean(value && SAFE_COLOR_RE.test(value.trim()))
}

/** Preload via a hidden Image() so a broken URL never produces a broken-paint; resolves false on error. */
function preloadImage(url: string): { promise: Promise<boolean>; cancel: () => void } {
  const img = new Image()
  let settled = false
  let resolveFn: (ok: boolean) => void = () => {}

  const promise = new Promise<boolean>((resolve) => {
    resolveFn = resolve
    img.onload = () => {
      if (settled) return
      settled = true
      resolve(true)
    }
    img.onerror = () => {
      if (settled) return
      settled = true
      resolve(false)
    }
    img.src = url
  })

  const cancel = () => {
    if (settled) return
    settled = true
    // Late native callbacks become no-ops; clearing src aborts the request where supported.
    img.onload = null
    img.onerror = null
    img.src = ''
    resolveFn(false)
  }

  return { promise, cancel }
}

function FooterLocaleSwitcher({ className }: { className?: string }) {
  const locale = useOptionalLocale()
  if (!locale) return null
  return <LanguageSwitcher className={className} />
}

export function AuthPageWrapper({ children, realmName, whiteLabel }: AuthPageWrapperProps) {
  const brandName = resolveBrandName(whiteLabel, realmName)
  const logoUrl = whiteLabel?.logoUrl?.trim() || null
  const faviconUrl = whiteLabel?.faviconUrl?.trim() || null
  const accentColor = whiteLabel?.accentColor?.trim() || null
  const background = whiteLabel?.background ?? null
  const footerText = whiteLabel?.footerText?.trim() || null

  const [logoFailed, setLogoFailed] = useState(false)

  useEffect(() => {
    const previousTitle = document.title
    document.title = brandName

    const existing = document.querySelector<HTMLLinkElement>('link[rel~="icon"]')
    const icon = existing ?? document.createElement('link')
    const previousRel = icon.getAttribute('rel')
    const previousHref = icon.getAttribute('href')
    const created = existing === null
    const restoreIcon = () => {
      if (created) {
        icon.remove()
      } else {
        if (previousRel === null) icon.removeAttribute('rel')
        else icon.setAttribute('rel', previousRel)
        if (previousHref === null) icon.removeAttribute('href')
        else icon.setAttribute('href', previousHref)
      }
    }

    if (faviconUrl) {
      icon.rel = 'icon'
      icon.href = faviconUrl
      icon.addEventListener('error', restoreIcon, { once: true })
      if (created) document.head.appendChild(icon)
    }

    return () => {
      document.title = previousTitle
      if (!faviconUrl) return
      icon.removeEventListener('error', restoreIcon)
      restoreIcon()
    }
  }, [brandName, faviconUrl])

  // Preload before painting so a broken URL silently keeps the default gradient.
  const [bgImageUrl, setBgImageUrl] = useState<string | null>(null)

  useEffect(() => {
    const url = background?.type === 'image' ? background.value?.trim() || null : null
    if (!url) {
      // Deferred reset: never setState synchronously in the effect body.
      const id = window.setTimeout(() => setBgImageUrl(null), 0)
      return () => window.clearTimeout(id)
    }
    const { promise, cancel } = preloadImage(url)
    promise.then((ok) => {
      if (ok) setBgImageUrl(url)
      else setBgImageUrl(null)
    })
    return cancel
  }, [background])

  // Accent color overrides only the --primary/--ring custom properties, never className.
  const rootStyle: CSSProperties = {}
  if (isValidAccentColor(accentColor)) {
    ;(rootStyle as Record<string, string>)['--primary'] = accentColor
    ;(rootStyle as Record<string, string>)['--ring'] = accentColor
  }

  if (background?.type === 'gradient' && isSafeGradient(background.value)) {
    ;(rootStyle as Record<string, string>)['backgroundImage'] = background.value.trim()
  } else if (bgImageUrl) {
    ;(rootStyle as Record<string, string>)['backgroundImage'] = `url("${bgImageUrl}")`
    ;(rootStyle as Record<string, string>)['backgroundSize'] = 'cover'
    ;(rootStyle as Record<string, string>)['backgroundPosition'] = 'center'
  }

  const showLogoImg = Boolean(logoUrl) && !logoFailed

  return (
    <div
      data-testid="auth-page-root"
      className="flex h-dvh flex-col items-center justify-start overflow-y-auto bg-background px-4 pt-6 pb-8 md:pt-16 md:pb-16"
      style={rootStyle}
    >
      <div className="w-full max-w-sm">
        <div className="mb-8">
          {realmName && realmName !== brandName && (
            <div
              className="text-[11px] font-medium uppercase tracking-[0.1em] text-muted-foreground"
              data-testid="auth-realm-eyebrow"
            >
              {realmName}
            </div>
          )}
          {showLogoImg ? (
            <img
              data-testid="auth-brand-logo"
              src={logoUrl ?? undefined}
              alt=""
              className="mt-2 h-10 w-auto object-contain"
              onError={() => setLogoFailed(true)}
            />
          ) : (
            <div
              data-testid="auth-brand-text"
              className="mt-2 font-display text-3xl font-light uppercase tracking-[0.18em] text-foreground"
            >
              {brandName}
            </div>
          )}
          {/* Gold-foil mini rule — thin accent line only (DESIGN.md §1 金箔法则). */}
          <div aria-hidden="true" className="mt-4 h-[2.5px] w-8 rounded-full bg-gold" />
        </div>
        {children}
        {/* Testid wraps only the footer text: hoisting it would leak the switcher label into e2e assertions. */}
        <div className="mt-8 border-t border-border pt-4">
          <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground">
            <div data-testid={footerText ? 'auth-brand-footer' : 'auth-powered-by'}>
              {/* New tab: a user mid-login must never navigate away from this page. */}
              {footerText || (
                <a
                  href={BRAND_WEBSITE_URL}
                  target="_blank"
                  rel="noopener noreferrer"
                  className="underline-offset-4 hover:text-foreground hover:underline"
                >
                  {m['auth.powered_by']({ name: BRAND_NAME })}
                </a>
              )}
            </div>
            <FooterLocaleSwitcher className="h-auto w-auto border-0 bg-transparent px-1 py-0.5 text-xs text-muted-foreground hover:text-foreground focus:ring-0 focus:ring-offset-0" />
          </div>
        </div>
      </div>
    </div>
  )
}
