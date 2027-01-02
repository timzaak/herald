import { GroupActions } from './employee-groups-page'
import { eicStatus } from '@/lib/eic-error-utils'
import { useEffect, useState } from 'react'
import { useNavigate } from '@tanstack/react-router'
import {
  getEmployeeGroup,
  listGroupAppAssignments,
  addEmployeeGroupMembers,
  removeEmployeeGroupMember,
} from '@/lib/api-generated'
import {
  realmPath,
  useResolvedRealmContext,
  useCurrentSearch,
  useLastPathSegment,
} from '@/lib/realm-routing'
import { PERMISSION } from '@/lib/constants/auth-constants'
import { usePermission } from '@/hooks/use-permission'
import { AccessDenied, PageHeader } from '@/components/shared'
import { useEicAction, useEicPermissions, useEicQuery } from '@/components/identity-center/use-eic'
import { QueryFeedback, Pages } from '@/components/identity-center/actions'
import {
  PeoplePicker,
  AssignApp,
  RemoveAssignment,
  type Selection,
} from '@/components/identity-center/assignments'
import { Button } from '@/components/ui/button'
import { m } from '@/paraglide/messages'

export function EmployeeGroupDetailPage() {
  const { hasPermission: can } = usePermission()
  const view = can(PERMISSION.USERS_VIEW)
  const manage = can(PERMISSION.USERS_MANAGE)
  const { view: apps, manage: write } = useEicPermissions()
  const realm = useResolvedRealmContext()
  const back = realmPath(realm, '/manage/employee-groups')
  const groupId = useLastPathSegment()
  const { page: urlPage = 1 } = useCurrentSearch<{ page?: number }>()
  const navigate = useNavigate()
  const [selection, change] = useState<Selection>({})
  const action = useEicAction()
  const query = useEicQuery(
    ['group', groupId, urlPage],
    () => getEmployeeGroup({ path: { groupId }, query: { page: urlPage } }),
    view
  )
  const assigned = useEicQuery(
    ['group-apps', groupId],
    () => listGroupAppAssignments({ path: { groupId } }),
    apps
  )
  // A URL page can point past the member list (deep link, or members removed
  // after the page was captured): pull the URL back into range.
  useEffect(() => {
    if (!query.data) return
    const maxPage = Math.max(1, Math.ceil(query.data.totalMembers / query.data.pageSize))
    if (urlPage > maxPage) navigate({ to: '.', search: { page: maxPage }, replace: true })
  }, [query.data, urlPage, navigate])
  if (!view) return <AccessDenied />
  if (!query.data) return <QueryFeedback query={query} />
  const { group, members, totalMembers, pageSize } = query.data
  const impact = assigned.data?.map((app) => app.clientName).join(', ') || group.assignedAppCount
  return (
    <div className="space-y-5 break-words">
      <a href={back} className="inline-flex items-center min-h-11 underline">
        ← {m['eic.groups']()}
      </a>
      <PageHeader title={group.name} />
      {manage && <GroupActions group={group} erased={() => navigate({ to: back })} />}
      <p>{group.description}</p>
      <QueryFeedback query={query} />
      {manage && (
        <details>
          <summary className="min-h-11 cursor-pointer">{m['eic.addMembers']()}</summary>
          <PeoplePicker
            exclude={members.map((u) => u.userId)}
            selection={selection}
            change={change}
          />
          <Button
            className="min-h-11"
            disabled={action.pending || !Object.keys(selection).length}
            onClick={() =>
              action.ask({
                title: m['eic.addMembers'](),
                details: (
                  <>
                    {group.name} · {Object.values(selection).join(', ')} → {impact}.{' '}
                    {m['eic.grant']()}
                  </>
                ),
                run: () =>
                  addEmployeeGroupMembers({
                    path: { groupId },
                    body: { userIds: Object.keys(selection) },
                  }),
                // Backend dedupes silently (ON CONFLICT DO NOTHING); surface
                // skipped-existing so "saved" never overstates what changed.
                savedMessage: (r) => {
                  const res = (r as { data?: { addedCount: number; skippedExistingCount: number } })
                    .data
                  return res && res.skippedExistingCount > 0
                    ? m['eic.membersSaved']({
                        added: res.addedCount,
                        skipped: res.skippedExistingCount,
                      })
                    : m['eic.saved']()
                },
                done: () => change({}),
              })
            }
          >
            {m['eic.addMembers']()} ({Object.keys(selection).length})
          </Button>
        </details>
      )}
      {action.dialog}
      {!totalMembers && <p>{m['eic.emptyGroup']()}</p>}
      {members.map((u) => (
        <div
          className="flex flex-wrap justify-between items-center gap-2 border-b pb-2"
          key={u.userId}
        >
          <div>
            <a
              className="inline-flex items-center min-h-11 underline"
              href={realmPath(realm, '/manage/users/' + u.userId)}
            >
              {u.email}
            </a>{' '}
            {u.nickname} · {eicStatus(u.status)} <time>{u.joinedAt}</time>
          </div>
          {manage && (
            <Button
              variant="outline"
              className="min-h-11"
              disabled={action.pending}
              onClick={() =>
                action.ask({
                  title: m['eic.removeMember'](),
                  details: (
                    <>
                      {group.name} · {u.email} → {impact}. {m['eic.loss']()}
                    </>
                  ),
                  run: () => removeEmployeeGroupMember({ path: { groupId, userId: u.userId } }),
                })
              }
            >
              {m['eic.removeMember']()}
            </Button>
          )}
        </div>
      ))}
      <Pages
        page={Math.min(urlPage, Math.max(1, Math.ceil(totalMembers / pageSize)))}
        total={totalMembers}
        size={pageSize}
        change={(page) => navigate({ to: '.', search: { page } })}
      />
      {!apps && <p>{m['eic.restrictedApps']()}</p>}
      {apps && (
        <section className="space-y-3">
          <h2 className="font-semibold">{m['eic.assignments']()}</h2>
          <QueryFeedback query={assigned} />
          {assigned.data?.length === 0 && <p>{write ? m['eic.pickApp']() : m['eic.askApp']()}</p>}
          {assigned.data?.map((a) => (
            <div key={a.assignmentId}>
              {a.clientName} · {a.clientId} · {a.protocol} ·{' '}
              {a.assignmentRequired ? m['eic.gateOn']() : m['eic.gateOff']()} ·{' '}
              {a.outboundScimEnabled ? m['eic.scimOn']() : m['eic.scimOff']()}{' '}
              {write && <RemoveAssignment name={group.name + ' · ' + a.clientName} {...a} />}
            </div>
          ))}
          {write && (
            <AssignApp
              groupId={groupId}
              name={group.name + ' · ' + m['eic.people']() + ' ' + group.memberCount}
            />
          )}
        </section>
      )}
    </div>
  )
}
