import { realmPath, useResolvedRealmContext } from '@/lib/realm-routing'
import { m } from '@/paraglide/messages'
export function MfaEnrollmentRequiredCard() {
  const realm = useResolvedRealmContext()
  return (
    <section role="alert" className="space-y-4">
      <p>{m['eic.enroll']()}</p>
      <a className="flex min-h-11 items-center underline" href={realmPath(realm, '/user/security')}>
        {m['eic.security']()}
      </a>
      <a className="flex min-h-11 items-center underline" href={realmPath(realm, '/user/apps')}>
        {m['eic.apps']()}
      </a>
    </section>
  )
}
