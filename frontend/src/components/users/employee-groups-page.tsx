import { useEffect, useState } from 'react'
import { useNavigate } from '@tanstack/react-router'
import {
  listEmployeeGroups,
  listGroupAppAssignments,
  createEmployeeGroup,
  updateEmployeeGroup,
  deleteEmployeeGroup,
  type EmployeeGroupSummary,
} from '@/lib/api-generated'
import { useCurrentSearch, useResolvedRealmContext, realmPath } from '@/lib/realm-routing'
import { groupNameSchema } from '@/lib/schemas/identity-center'
import { PERMISSION } from '@/lib/constants/auth-constants'
import { usePermission } from '@/hooks/use-permission'
import { useUrlSyncedInput } from '@/hooks/use-url-synced-input'
import { useUnsavedChangesGuard } from '@/hooks/use-unsaved-changes-guard'
import {
  AccessDenied,
  PageHeader,
  UnsavedChangesGuardDialog,
  ConfirmDialog,
} from '@/components/shared'
import { useEicAction, useEicPermissions, useEicQuery } from '@/components/identity-center/use-eic'
import { QueryFeedback, Pages } from '@/components/identity-center/actions'
import { Input } from '@/components/ui/input'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogTitle } from '@/components/ui/dialog'
import { m } from '@/paraglide/messages'
import { useMutation, useQueryClient } from '@tanstack/react-query'
import { handleApiResponse } from '@/lib/api-utils'
import { eicError } from '@/lib/eic-error-utils'
import { queryKeys } from '@/data/query-options'

export function EmployeeGroupsPage() {
  const { hasPermission: can } = usePermission()
  const view = can(PERMISSION.USERS_VIEW)
  const manage = can(PERMISSION.USERS_MANAGE)
  const realm = useResolvedRealmContext()
  const { page = 1, search } = useCurrentSearch<{ page?: number; search?: string }>()
  const navigate = useNavigate()
  // Debounced URL commit: one search request per pause, not per keystroke.
  const [searchInput, setSearchInput] = useUrlSyncedInput(search ?? '', (value) =>
    navigate({ to: '.', replace: true, search: { page: 1, search: value } })
  )
  const [creating, setCreating] = useState(false)

  const query = useEicQuery(
    ['groups', page, search],
    () => listEmployeeGroups({ query: { page, search } }),
    view
  )
  // A URL page can point past the shrunken list (deep link, or the last group
  // on the final page deleted): pull the URL back into range.
  useEffect(() => {
    if (!query.data) return
    const maxPage = Math.max(1, Math.ceil(query.data.total / query.data.pageSize))
    if (page > maxPage) navigate({ to: '.', replace: true, search: { page: maxPage, search } })
  }, [query.data, page, search, navigate])
  if (!view) return <AccessDenied />
  return (
    <div className="space-y-5">
      <PageHeader title={m['eic.groups']()} />
      <div className="flex flex-wrap gap-3">
        <Input
          className="max-w-sm min-h-11"
          type="search"
          aria-label={m['eic.groupName']()}
          placeholder={m['eic.groupName']()}
          value={searchInput}
          onChange={(e) => setSearchInput(e.target.value)}
        />
        {manage && (
          <Button className="min-h-11" onClick={() => setCreating(true)}>
            {m['eic.create']()}
          </Button>
        )}
      </div>
      <QueryFeedback query={query} />
      {query.data?.items.length === 0 && (
        <p>{search ? m['eic.noResults']() : manage ? m['eic.first']() : m['eic.noGroups']()}</p>
      )}
      {query.data?.items.map((group) => (
        <article
          key={group.id}
          className="flex flex-wrap justify-between items-center gap-4 border-b pb-4"
        >
          <div className="min-w-0 break-words">
            <a
              className="inline-flex min-h-11 items-center font-semibold underline"
              href={realmPath(realm, '/manage/employee-groups/' + group.id)}
            >
              {group.name}
            </a>
            <p>{group.description}</p>
            <time className="hidden sm:block text-sm text-muted-foreground">{group.updatedAt}</time>
            <p>
              {m['eic.people']()} · {group.memberCount} / {m['eic.assignments']()} ·{' '}
              {group.assignedAppCount}
            </p>
          </div>
          {manage && <GroupActions group={group} />}
        </article>
      ))}
      {query.data && (
        <Pages
          page={page}
          size={query.data.pageSize}
          total={query.data.total}
          change={(page) => navigate({ to: '.', search: { page, search } })}
        />
      )}

      {creating && manage && (
        <GroupEditor realmId={realm.realmId} group={null} close={() => setCreating(false)} />
      )}
    </div>
  )
}
function GroupEditor({
  group,
  close,
  realmId,
}: {
  group: EmployeeGroupSummary | null
  close: () => void
  realmId: string
}) {
  const [name, setName] = useState(group?.name ?? '')
  const [description, setDescription] = useState(group?.description ?? '')
  const dirty = name !== (group?.name ?? '') || description !== (group?.description ?? '')
  const blocker = useUnsavedChangesGuard(dirty)
  const [discard, setDiscard] = useState(false)
  const client = useQueryClient()
  const save = useMutation({
    mutationFn: async () => {
      const body = { name: name.trim(), description }
      return handleApiResponse(
        group
          ? await updateEmployeeGroup({ path: { groupId: group.id }, body })
          : await createEmployeeGroup({ body })
      )
    },
    onSuccess: () => {
      client.invalidateQueries({ queryKey: queryKeys.eic(realmId) })
      close()
    },
  })
  return (
    <>
      {' '}
      <Dialog
        open
        onOpenChange={(open) => {
          if (!open && !save.isPending) {
            if (dirty) setDiscard(true)
            else close()
          }
        }}
      >
        <DialogContent className="[&_[data-slot=dialog-close]]:size-11 [&_[data-slot=dialog-close]]:top-1 [&_[data-slot=dialog-close]]:right-1">
          <DialogTitle>{group ? m['common.edit']() : m['eic.create']()}</DialogTitle>
          <form
            className="space-y-4"
            onSubmit={(event) => {
              event.preventDefault()
              save.mutate()
            }}
          >
            <label className="block space-y-1">
              {m['eic.groupName']()}
              <Input
                className="min-h-11"
                required
                maxLength={100}
                value={name}
                aria-invalid={save.isError}
                aria-describedby={save.isError ? 'group-error' : undefined}
                disabled={save.isPending}
                onChange={(e) => {
                  setName(e.target.value)
                  save.reset()
                }}
              />
            </label>
            {save.isError && (
              <p id="group-error" role="alert">
                {eicError(save.error)}
              </p>
            )}
            <label className="block space-y-1">
              {m['common.description']()}
              <Input
                className="min-h-11"
                maxLength={500}
                value={description}
                disabled={save.isPending}
                onChange={(e) => setDescription(e.target.value)}
              />
            </label>
            <Button
              className="min-h-11"
              disabled={save.isPending || !groupNameSchema.safeParse(name).success}
            >
              {save.isPending ? m['eic.working']() : m['common.save']()}
            </Button>
          </form>
        </DialogContent>
      </Dialog>
      <UnsavedChangesGuardDialog blocker={blocker} />
      {discard && (
        <ConfirmDialog
          open
          title={m['eic.discard']()}
          description={m['eic.discardNote']()}
          confirmLabel={m['eic.confirm']()}
          cancelLabel={m['common.cancel']()}
          onOpenChange={setDiscard}
          onConfirm={close}
          contentClassName="[&_button]:min-h-11"
        />
      )}
    </>
  )
}

export function GroupActions({
  group,
  erased,
}: {
  group: EmployeeGroupSummary
  erased?: () => void
}) {
  const [editing, setEditing] = useState(false)
  const realm = useResolvedRealmContext()
  const action = useEicAction()
  const { view: canViewApps } = useEicPermissions()
  const preview = useEicQuery(
    ['delete-group-preview', group.id],
    () => listGroupAppAssignments({ path: { groupId: group.id } }),
    false
  )

  async function reviewDeletion() {
    const result = canViewApps ? await preview.refetch() : null
    if (result && !result.isSuccess) return
    const apps = result?.data
    action.ask({
      title: m['eic.deleteGroup'](),
      details: (
        <>
          {group.name} · {m['eic.people']()} {group.memberCount} / {m['eic.assignments']()}{' '}
          {apps?.length ?? group.assignedAppCount}
          {apps?.map((app) => (
            <span key={app.assignmentId} className="mt-2 block">
              {app.clientName} ({app.clientId}) ·{' '}
              {!app.assignmentRequired
                ? m['eic.open']()
                : app.outboundScimEnabled
                  ? m['eic.groupScim']()
                  : m['eic.groupLocal']()}
            </span>
          ))}
          {!apps && group.assignedAppCount > 0 && (
            <span className="mt-2 block">
              {m['eic.restrictedApps']()} {m['eic.groupRestrictedLoss']()}
            </span>
          )}
        </>
      ),
      done: erased,
      run: () => deleteEmployeeGroup({ path: { groupId: group.id } }),
    })
  }

  return (
    <>
      <div className="flex gap-2">
        <Button className="min-h-11" variant="outline" onClick={() => setEditing(true)}>
          {m['common.edit']()}
        </Button>
        <Button
          variant="outline"
          className="min-h-11"
          disabled={action.pending || preview.isFetching}
          onClick={reviewDeletion}
        >
          {preview.isFetching ? m['eic.loading']() : m['eic.deleteGroup']()}
        </Button>
      </div>

      {canViewApps && preview.isError && (
        <p role="alert">
          {eicError(preview.error)}{' '}
          <Button className="min-h-11" variant="outline" onClick={reviewDeletion}>
            {m['common.retry']()}
          </Button>
        </p>
      )}
      {action.dialog}
      {editing && (
        <GroupEditor realmId={realm.realmId} group={group} close={() => setEditing(false)} />
      )}
    </>
  )
}
