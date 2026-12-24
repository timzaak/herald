import { Link, useLocation } from '@tanstack/react-router'
import { ArrowLeft } from 'lucide-react'
import { m } from '@/paraglide/messages'
import { realmPath } from '@/lib/realm-routing'
import { useProfileMenu } from '@/components/profile/profile-nav'

export function ProfileMobileHeader() {
  const location = useLocation()
  const { realmContext, realmId, menuItems } = useProfileMenu()

  // Matched by path only: this header is the section page's only mobile chrome and must not
  // depend on feature-gate visibility (a failed query would strip the only navigation).
  const current = menuItems.find((item) => location.pathname === item.path)

  if (!current) return null

  return (
    <header
      data-testid="profile-mobile-header"
      className="flex items-center gap-1 border-b border-border bg-background px-2 py-2 md:hidden"
    >
      <Link
        to={realmPath({ ...realmContext, realmId }, '/user')}
        aria-label={m['profile_hub.back']()}
        data-testid="profile-mobile-back"
        className="flex h-10 w-10 shrink-0 items-center justify-center rounded-lg text-foreground transition-colors hover:bg-accent"
      >
        <ArrowLeft className="size-5" />
      </Link>
      <h1
        className="min-w-0 truncate px-1 text-base font-semibold tracking-tight"
        data-testid="profile-mobile-title"
      >
        {current.label()}
      </h1>
    </header>
  )
}
