import { eicStatus } from '@/lib/eic-error-utils'
import { usePermission } from '@/hooks/use-permission'
import { PERMISSION } from '@/lib/constants/auth-constants'
import {
  getUserOffboardingSummary,
  listUserAppAssignments,
  listUserGroups,
  retryScimProvisioningLink,
} from '@/lib/api-generated'
import { useEicAction, useEicPermissions, useEicQuery } from '@/components/identity-center/use-eic'
import { QueryFeedback } from '@/components/identity-center/actions'
import { AssignApp, Sources, RemoveAssignment } from '@/components/identity-center/assignments'
import { Button } from '@/components/ui/button'
import { realmPath, useResolvedRealmContext } from '@/lib/realm-routing'
import { m } from '@/paraglide/messages'

export function UserIdentityCenterSections({ userId, email }: { userId: string; email: string }) {
  const realm = useResolvedRealmContext()
  const { hasPermission: can } = usePermission()
  const view = can(PERMISSION.USERS_VIEW)
  const { view: both, manage: write } = useEicPermissions()
  const path = { userId }
  const groups = useEicQuery(['user-groups', userId], () => listUserGroups({ path }), view)
  const apps = useEicQuery(['user-apps', userId], () => listUserAppAssignments({ path }), both)
  const summary = useEicQuery(
    ['offboarding', userId],
    () => getUserOffboardingSummary({ path }),
    both
  )
  const action = useEicAction()
  if (!view) return null
  return (
    <section className="space-y-4 break-words">
      <h2 className="font-semibold">{m['eic.groups']()}</h2>
      <QueryFeedback query={groups} />
      {groups.data?.length === 0 && (
        <a
          className="inline-flex min-h-11 items-center underline"
          href={realmPath(realm, '/manage/employee-groups')}
        >
          {m['eic.browseGroups']()}
        </a>
      )}
      {groups.data?.map((g) => (
        <a
          className="inline-flex min-h-11 items-center underline mr-4"
          key={g.id}
          href={realmPath(realm, '/manage/employee-groups/' + g.id)}
        >
          {g.name}
        </a>
      ))}
      {!both && <p>{m['eic.restrictedApps']()}</p>}
      {both && (
        <>
          <h2 className="font-semibold">{m['eic.assignments']()}</h2>
          <QueryFeedback query={apps} />
          {write && <AssignApp userId={userId} name={email} />}
          {apps.data?.apps.length === 0 && <p>{write ? m['eic.pickApp']() : m['eic.askApp']()}</p>}
          {apps.data?.apps.map((a) => (
            <article className="space-y-2 border-b py-3" key={a.clientAppId}>
              <a
                href={realmPath(realm, '/manage/client-apps/' + a.clientAppId + '/edit')}
                className="underline inline-flex min-h-11 items-center"
              >
                {a.clientName}
              </a>{' '}
              · {a.protocol} {a.requireMfa && 'MFA'}
              {!a.assignmentRequired && <p>{m['eic.open']()}</p>}
              <Sources sources={a.sources} />
              {write &&
                a.sources
                  .filter((s) => !s.groupId)
                  .map((s) => (
                    <RemoveAssignment
                      key={s.assignmentId}
                      assignmentId={s.assignmentId}
                      name={email + ' · ' + a.clientName}
                      clientAppId={a.clientAppId}
                      assignmentRequired={a.assignmentRequired}
                      outboundScimEnabled={a.outboundScimEnabled}
                      last={a.sources.length === 1}
                    />
                  ))}
              <p>
                Herald · {eicStatus(a.heraldAccessStatus)} / SCIM ·{' '}
                {eicStatus(a.scimLink?.linkStatus)}
              </p>
              {a.scimLink?.outcomeUnknown && <p>{m['eic.unknown']()}</p>}
              <p>{m['eic.session']()}</p>
            </article>
          ))}
          <QueryFeedback query={summary} />
          {summary.data &&
            (summary.data.userStatus === 'forbidden' ||
              summary.data.apps.some((a) => a.downstreamAccountStatus.startsWith('deactivat'))) && (
              <>
                <h2 className="font-semibold">{m['eic.offboarding']()}</h2>
                {summary.data.heraldSessionsRevoked && <p>{m['eic.revoked']()}</p>}
                {summary.data.apps.map((a) => (
                  <article key={a.clientAppId} className="space-y-2 rounded-lg border p-4">
                    <strong>{a.clientName}</strong>
                    <p>
                      Herald · {eicStatus(a.heraldAccessStatus)} / SCIM ·{' '}
                      {eicStatus(a.downstreamAccountStatus)}
                    </p>
                    {a.outcomeUnknown && <p>{m['eic.unknown']()}</p>}
                    <p>{a.lastErrorMessage}</p>
                    <p>{m['eic.session']()}</p>
                    {a.canRetry && a.scimLinkId && can(PERMISSION.CLIENTS_MANAGE) && (
                      <Button
                        className="min-h-11"
                        disabled={action.pending}
                        onClick={() =>
                          action.ask({
                            title: m['eic.retryDisable'](),
                            details: email + ' · ' + a.clientName,
                            run: () =>
                              retryScimProvisioningLink({
                                path: { clientAppId: a.clientAppId, linkId: a.scimLinkId! },
                              }),
                          })
                        }
                      >
                        {m['eic.retryDisable']()}
                      </Button>
                    )}
                  </article>
                ))}
                {action.dialog}
              </>
            )}
        </>
      )}
    </section>
  )
}
