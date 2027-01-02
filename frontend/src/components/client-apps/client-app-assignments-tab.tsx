import { eicStatus } from '@/lib/eic-error-utils'
import { useMemo, useState } from 'react'
import { createAppAssignments, listAppAssignments } from '@/lib/api-generated'
import { useEicAction, useEicPermissions, useEicQuery } from '@/components/identity-center/use-eic'
import { QueryFeedback, Pages } from '@/components/identity-center/actions'
import {
  PeoplePicker,
  RemoveAssignment,
  Sources,
  type Selection,
} from '@/components/identity-center/assignments'
import { Button } from '@/components/ui/button'
import { m } from '@/paraglide/messages'

export function ClientAppAssignmentsTab({
  clientAppId,
  name,
  security,
  dirty,
}: {
  clientAppId: string
  name: string
  security: () => void
  dirty: (changed: boolean) => void
}) {
  const { view, manage } = useEicPermissions()
  const path = { clientAppId }
  const query = useEicQuery(['assignments', clientAppId], () => listAppAssignments({ path }), view)
  const action = useEicAction()
  const [users, setUsers] = useState<Selection>({})
  const [groups, setGroups] = useState<Selection>({})
  const [filter, setFilter] = useState('')
  // The backend returns effective employees unpaginated; slice client-side so
  // a company-wide app can't mount thousands of rows per selection click.
  const EFFECTIVE_PAGE_SIZE = 20
  const [effectivePage, setEffectivePage] = useState(1)
  const data = query.data
  const effectiveByUser = useMemo(
    () => new Map(data?.effectiveEmployees.map((e) => [e.userId, e]) ?? []),
    [data]
  )
  if (!view) return <p role="alert">{m['eic.needBoth']()}</p>
  if (!data) return <QueryFeedback query={query} />
  const isLastSource = (
    userId: string | null | undefined,
    assignmentId: string
  ): boolean | undefined => {
    if (!userId) return undefined
    const employee = effectiveByUser.get(userId)
    if (!employee || !employee.sources.some((s) => s.assignmentId === assignmentId))
      return undefined
    return employee.sources.every((s) => s.assignmentId === assignmentId)
  }
  // Clamp against the current list length: after a refetch shrinks the set
  // (assignment removed), a stale page would otherwise render as empty.
  const effectiveTotalPages = Math.max(
    1,
    Math.ceil(data.effectiveEmployees.length / EFFECTIVE_PAGE_SIZE)
  )
  const clampedPage = Math.min(effectivePage, effectiveTotalPages)
  const pagedEmployees = data.effectiveEmployees.slice(
    (clampedPage - 1) * EFFECTIVE_PAGE_SIZE,
    clampedPage * EFFECTIVE_PAGE_SIZE
  )
  const labels = [...Object.values(users), ...Object.values(groups)]
  return (
    <div className="space-y-5 break-words">
      <QueryFeedback query={query} />
      {!data.assignmentRequired && (
        <p>
          {m['eic.open']()}{' '}
          <Button className="min-h-11" variant="outline" onClick={security}>
            {m['eic.security']()}
          </Button>
        </p>
      )}
      {manage && (
        <details>
          <summary className="min-h-11 cursor-pointer">{m['eic.addAssignment']()}</summary>
          <div className="grid gap-4 md:grid-cols-2">
            <PeoplePicker
              selection={users}
              change={(next) => {
                setUsers(next)
                dirty(!!(Object.keys(next).length + Object.keys(groups).length))
              }}
            />
            <PeoplePicker
              groups
              selection={groups}
              change={(next) => {
                setGroups(next)
                dirty(!!(Object.keys(next).length + Object.keys(users).length))
              }}
            />
          </div>
          <Button
            className="min-h-11"
            disabled={!labels.length || action.pending}
            onClick={() =>
              action.ask({
                title: m['eic.addAssignment'](),
                details: (
                  <>
                    {name} ·{' '}
                    {Object.keys(users).length > 0 && (
                      <span>
                        {m['eic.people']()} · {Object.values(users).join(', ')}{' '}
                      </span>
                    )}
                    {Object.keys(groups).length > 0 && (
                      <span>
                        {m['eic.groups']()} · {Object.values(groups).join(', ')}{' '}
                      </span>
                    )}
                    .{' '}
                    {!data.assignmentRequired
                      ? m['eic.open']()
                      : data.outboundScimEnabled
                        ? m['eic.grant']()
                        : m['eic.grantLocal']()}
                  </>
                ),
                run: () =>
                  createAppAssignments({
                    path,
                    body: { userIds: Object.keys(users), groupIds: Object.keys(groups) },
                  }),
                done: () => {
                  setGroups({})
                  setUsers({})
                  dirty(false)
                },
              })
            }
          >
            {m['eic.assign']()} ({labels.length})
          </Button>
        </details>
      )}
      {action.dialog}
      <select
        aria-label={m['eic.assignments']()}
        className="min-h-11 border rounded-md bg-background"
        value={filter}
        onChange={(e) => setFilter(e.target.value)}
      >
        <option value="">{m['eic.all']()}</option>
        <option value="user">{m['eic.people']()}</option>
        <option value="group">{m['eic.groups']()}</option>
      </select>
      {data.directAndGroupAssignments.length === 0 && <p>{m['eic.emptyAssignments']()}</p>}
      {data.directAndGroupAssignments
        .filter((a) => !filter || filter === a.principalType)
        .map((a) => (
          <div
            key={a.assignmentId}
            className="flex flex-wrap items-center justify-between border-b py-2"
          >
            {a.userEmail ?? a.groupName} {a.groupMemberCount}
            {manage && (
              <RemoveAssignment
                assignmentRequired={data.assignmentRequired}
                outboundScimEnabled={data.outboundScimEnabled}
                last={
                  a.principalType === 'user' ? isLastSource(a.userId, a.assignmentId) : undefined
                }
                name={
                  name +
                  ' · ' +
                  (a.principalType === 'user'
                    ? m['eic.people']() + ' · ' + a.userEmail
                    : m['eic.groups']() +
                      ' · ' +
                      a.groupName +
                      ' · ' +
                      m['eic.people']() +
                      ' ' +
                      a.groupMemberCount)
                }
                clientAppId={clientAppId}
                assignmentId={a.assignmentId}
              />
            )}
          </div>
        ))}
      <h2 className="font-semibold">{m['eic.effective']()}</h2>
      {pagedEmployees.map((a) => (
        <article key={a.userId} className="space-y-2 border-b py-3">
          <strong>{a.email}</strong> {a.nickname} · {eicStatus(a.userStatus)}
          <Sources sources={a.sources} />
          Herald · {eicStatus(a.accessStatus)} / SCIM · {eicStatus(a.scimLinkStatus)}
          <p>{m['eic.session']()}</p>
        </article>
      ))}
      <Pages
        page={clampedPage}
        total={data.effectiveEmployees.length}
        size={EFFECTIVE_PAGE_SIZE}
        change={setEffectivePage}
      />
    </div>
  )
}
