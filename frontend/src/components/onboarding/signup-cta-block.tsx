import { useQuery } from '@tanstack/react-query'
import { Link } from '@tanstack/react-router'
import { Rocket } from 'lucide-react'
import { signupStatusQueryOptions } from '@/data/query-options'
import { ADMIN_REALM_ID } from '@/lib/constants/auth-constants'
import { realmPath, type ResolvedRealmContext } from '@/lib/realm-routing'
import { Button } from '@/components/ui/button'
import { m } from '@/paraglide/messages'

interface SignupCtaBlockProps {
  realmContext: ResolvedRealmContext
}

/**
 * Fail-closed visibility: renders only on explicit `enabled === true`; loading/
 * disabled/failed queries stay silent. Audience gate enforced here — the
 * platform copy must never render outside the admin realm.
 */
export function SignupCtaBlock({ realmContext }: SignupCtaBlockProps) {
  const { data: signupStatus } = useQuery({
    ...signupStatusQueryOptions(ADMIN_REALM_ID),
    enabled: !realmContext.isCustomDomain,
  })

  // Creating a realm leaves the current realm: this entry belongs on the main host only.
  if (
    realmContext.isCustomDomain ||
    realmContext.realmId !== ADMIN_REALM_ID ||
    signupStatus?.enabled !== true
  ) {
    return null
  }

  // DESIGN.md §2.1 inset panel, subordinate to the login form; gold foil on the Rocket icon only (§1/§2.2).
  return (
    <div
      data-testid="signup-cta-block"
      className="mb-6 w-full rounded-lg border border-border bg-secondary p-5"
    >
      <div className="flex items-center gap-2">
        <Rocket className="size-4 text-gold-deep" aria-hidden="true" />
        <h2 className="text-sm font-semibold tracking-tight text-foreground">
          {m['auth.login.signup_cta_title']()}
        </h2>
      </div>
      <p className="mt-2 text-sm leading-relaxed text-muted-foreground">
        {m['auth.login.signup_cta_description']()}
      </p>
      <Button asChild variant="outline" className="mt-4 h-11 w-full" data-testid="signup-cta-link">
        <Link to={realmPath(realmContext, '/auth/signup')}>
          {m['auth.login.signup_cta_link']()}
        </Link>
      </Button>
    </div>
  )
}
