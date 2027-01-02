import { useState } from 'react'
import { useQuery } from '@tanstack/react-query'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { useDebounce } from '@/hooks/use-debounce'
import { useResolvedRealmId } from '@/lib/realm-routing'
import {
  listEmployeeGroups,
  createAppAssignments,
  deleteAppAssignment,
  type AssignmentSourceDto,
} from '@/lib/api-generated'
import { usersQueryOptions, clientAppsQueryOptions } from '@/data/query-options'
import { m } from '@/paraglide/messages'
import { useEicAction, useEicQuery } from './use-eic'
import { QueryFeedback, Pages } from './actions'

export function Sources({ sources }: { sources: AssignmentSourceDto[] }) {
  return (
    <div className="flex flex-wrap gap-2">
      {sources.map((s) => (
        <span key={s.assignmentId} className="rounded-md bg-muted px-2 py-1 text-sm">
          {s.groupName ?? m['eic.direct']()}
        </span>
      ))}
    </div>
  )
}

export type Selection = Record<string, string>
export function PeoplePicker({
  groups = false,
  exclude = [],
  selection,
  change,
}: {
  groups?: boolean
  exclude?: string[]
  selection: Selection
  change: (value: Selection) => void
}) {
  const realm = useResolvedRealmId()
  const [search, setSearch] = useState('')
  // Only the debounced value reaches the query keys: typing fires no requests.
  const debouncedSearch = useDebounce(search)
  const [page, setPage] = useState(1)
  const users = useQuery({
    ...usersQueryOptions(realm, {
      page: page - 1,
      pageSize: 10,
      email: debouncedSearch || undefined,
    }),
    enabled: !groups,
  })
  const team = useEicQuery(
    ['groups', page, debouncedSearch, 10],
    () => listEmployeeGroups({ query: { page, pageSize: 10, search: debouncedSearch } }),
    groups
  )
  const query = groups ? team : users
  const label = groups ? m['eic.groups']() : m['eic.people']()
  return (
    <fieldset className="min-w-0 space-y-2">
      <legend>{label}</legend>
      <Input
        className="min-h-11"
        aria-label={label}
        placeholder={groups ? m['eic.groupName']() : m['eic.email']()}
        value={search}
        onChange={(e) => {
          setPage(1)
          setSearch(e.target.value)
        }}
      />
      <QueryFeedback query={query} />
      {query.data?.items.map((item) => {
        if (exclude.includes(item.id)) return null
        const title =
          'email' in item
            ? item.email
            : item.name + ' · ' + m['eic.people']() + ' ' + item.memberCount
        return (
          <label key={item.id} className="flex items-center min-h-11 gap-3 break-all">
            <input
              type="checkbox"
              disabled={!selection[item.id] && Object.keys(selection).length >= 200}
              checked={!!selection[item.id]}
              onChange={(e) => {
                const next = { ...selection }
                if (e.target.checked) next[item.id] = title
                else delete next[item.id]
                change(next)
              }}
            />
            {title}
          </label>
        )
      })}
      {query.data && <Pages page={page} size={10} total={query.data.total} change={setPage} />}
    </fieldset>
  )
}

export function AssignApp({
  userId,
  groupId,
  name,
}: {
  userId?: string
  groupId?: string
  name: string
}) {
  const [page, setPage] = useState(1)
  const [selected, setSelected] = useState('')
  const apps = useQuery(
    clientAppsQueryOptions(useResolvedRealmId(), { page: page - 1, pageSize: 20 })
  )
  const action = useEicAction()
  const target = apps.data?.items.find((a) => a.id === selected)
  return (
    <div className="space-y-2">
      <QueryFeedback query={apps} />
      <select
        className="min-h-11 w-full rounded-md border bg-background px-3"
        aria-label={m['eic.choose']()}
        value={selected}
        onChange={(e) => setSelected(e.target.value)}
      >
        <option value="">{m['eic.choose']()}</option>
        {apps.data?.items
          .filter((a) => !a.isSystemBuiltin)
          .map((a) => (
            <option key={a.id} value={a.id}>
              {a.name}
            </option>
          ))}
      </select>
      {apps.data && (
        <Pages
          page={page}
          total={apps.data.total}
          size={20}
          change={(p) => {
            setSelected('')
            setPage(p)
          }}
        />
      )}
      <Button
        className="min-h-11"
        disabled={!target || action.pending}
        onClick={() =>
          target &&
          action.ask({
            title: m['eic.assign'](),
            details: (
              <>
                {name} → {target.name}.{' '}
                {target.assignmentRequired ? m['eic.grant']() : m['eic.open']()}
              </>
            ),
            run: () =>
              createAppAssignments({
                path: { clientAppId: target.id },
                body: { userIds: userId ? [userId] : [], groupIds: groupId ? [groupId] : [] },
              }),
            done: () => setSelected(''),
          })
        }
      >
        {m['eic.assign']()}
      </Button>
      {action.dialog}
    </div>
  )
}

export function RemoveAssignment({
  clientAppId,
  assignmentId,
  name,
  assignmentRequired,
  outboundScimEnabled,
  last,
}: {
  clientAppId: string
  assignmentId: string
  name: string
  assignmentRequired: boolean
  outboundScimEnabled: boolean
  last?: boolean
}) {
  const action = useEicAction()
  function impact() {
    if (!assignmentRequired) return m['eic.open']()
    if (last === false) return m['eic.otherSources']()
    if (last) return outboundScimEnabled ? m['eic.last']() : m['eic.lastLocal']()
    return outboundScimEnabled ? m['eic.loss']() : m['eic.groupLocal']()
  }
  return (
    <>
      <Button
        className="min-h-11"
        variant="outline"
        disabled={action.pending}
        onClick={() =>
          action.ask({
            title: m['eic.revoke'](),
            details: (
              <>
                {name}. {impact()}
              </>
            ),
            run: () => deleteAppAssignment({ path: { clientAppId, assignmentId } }),
          })
        }
      >
        {m['eic.revoke']()}
      </Button>
      {action.dialog}
    </>
  )
}
