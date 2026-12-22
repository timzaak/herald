import { useEffect, useState } from 'react'
import { useQuery } from '@tanstack/react-query'
import { type ColumnDef } from '@tanstack/react-table'
import { Button } from '@/components/ui/button'
import { Badge } from '@/components/ui/badge'
import { Switch } from '@/components/ui/switch'
import { DataTable, ConfirmDialog } from '@/components/shared'
import { m } from '@/paraglide/messages'
import {
  deleteExternalMcpResource,
  updateExternalMcpResource,
  type ExternalMcpResourceItem,
} from '@/lib/api-generated'
import { queryKeys, externalMcpResourcesQueryOptions } from '@/data/query-options'
import { useFormMutation } from '@/hooks/use-form-mutation'
import { ExternalMcpResourceDialog } from './external-mcp-resource-dialog'

interface ExternalMcpResourcesTabProps {
  realmId: string
  canManage: boolean
}

export function ExternalMcpResourcesTab({ realmId, canManage }: ExternalMcpResourcesTabProps) {
  const { data, isLoading, error, refetch } = useQuery(externalMcpResourcesQueryOptions(realmId))
  const items = data ?? []

  const [dialogOpen, setDialogOpen] = useState(false)
  const [editTarget, setEditTarget] = useState<ExternalMcpResourceItem | null>(null)
  const [deleteTarget, setDeleteTarget] = useState<ExternalMcpResourceItem | null>(null)

  // Both locks are per-row sets: a blanket clear or a single-slot refactor
  // would re-enable another row's switch while its own PUT is still flying
  // or unconfirmed, inviting a second stale-snapshot submission.
  const [statusErrorIds, setStatusErrorIds] = useState<string[]>([])
  const [togglingIds, setTogglingIds] = useState<string[]>([])

  // A successful list fetch is authoritative: stale unconfirmed locks must
  // not outlive it.
  useEffect(() => {
    setStatusErrorIds((previous) => (previous.length === 0 ? previous : []))
  }, [data])

  const listKey = queryKeys.externalMcpResources(realmId)

  const { mutate: deleteMutate } = useFormMutation({
    mutationFn: async (item: ExternalMcpResourceItem) => {
      const response = await deleteExternalMcpResource({ path: { resourceId: item.id } })
      if (response.error) throw response.error
      return response.data
    },
    getSuccessMessage: () => m['settings.external_mcp.deleted_success'](),
    invalidateQueries: [listKey],
  })

  const { mutate: toggleMutate } = useFormMutation({
    // The URI is immutable, so a toggle resubmits the row's full
    // mutable-field set with the flipped enabled flag.
    mutationFn: async (item: ExternalMcpResourceItem) => {
      const response = await updateExternalMcpResource({
        path: { resourceId: item.id },
        body: {
          displayName: item.displayName,
          scopes: item.scopes,
          enabled: !item.enabled,
        },
      })
      if (response.error) throw response.error
      return response.data
    },
    getSuccessMessage: (updated) =>
      m['settings.external_mcp.toggled_status']({
        name: updated.displayName,
        status: updated.enabled
          ? m['settings.external_mcp.status_enabled']()
          : m['settings.external_mcp.status_disabled'](),
      }),
    invalidateQueries: [listKey],
  })

  // A failed toggle may still have persisted server-side, so recovery must
  // re-fetch the real state instead of trusting the pre-toggle row.
  const refetchRealStatus = async (item: ExternalMcpResourceItem) => {
    try {
      const result = await refetch()
      if (result.error) throw result.error
      setStatusErrorIds((previous) => previous.filter((id) => id !== item.id))
    } catch {
      setStatusErrorIds((previous) =>
        previous.includes(item.id) ? previous : [...previous, item.id]
      )
    }
  }

  const handleToggleEnabled = async (item: ExternalMcpResourceItem) => {
    setTogglingIds((previous) => (previous.includes(item.id) ? previous : [...previous, item.id]))
    try {
      await toggleMutate(item)
    } catch {
      await refetchRealStatus(item)
    } finally {
      setTogglingIds((previous) => previous.filter((id) => id !== item.id))
    }
  }

  // Rebuilt per render: cells read live toggle state, so a memo would
  // invalidate on every interaction anyway and only hide stale closures.
  const columns: ColumnDef<ExternalMcpResourceItem>[] = [
    {
      id: 'displayName',
      accessorKey: 'displayName',
      header: m['settings.external_mcp.column_display_name'](),
      cell: ({ row }) => (
        <span
          className="font-medium"
          data-testid={`external-mcp-row-${row.original.id}-display-name`}
        >
          {row.original.displayName}
        </span>
      ),
    },
    {
      id: 'resourceUri',
      accessorKey: 'resourceUri',
      header: m['settings.external_mcp.column_resource_uri'](),
      cell: ({ row }) => (
        <span className="font-mono text-xs break-all" data-testid="external-mcp-row-uri">
          {row.original.resourceUri}
        </span>
      ),
    },
    {
      id: 'scopes',
      header: m['settings.external_mcp.column_scopes'](),
      cell: ({ row }) => (
        <span
          className="text-sm"
          title={row.original.scopes.join(', ')}
          data-testid="external-mcp-row-scope-count"
        >
          {m['settings.external_mcp.scope_count']({ count: row.original.scopes.length })}
        </span>
      ),
      meta: { hiddenOnMobile: true },
    },
    {
      id: 'enabled',
      header: m['settings.external_mcp.column_status'](),
      cell: ({ row }) => {
        const statusUnconfirmed = statusErrorIds.includes(row.original.id)
        // Serialize per row, not the whole table: an in-flight toggle must
        // not block an urgent disable of an unrelated row.
        const thisRowToggling = togglingIds.includes(row.original.id)
        return (
          <div className="flex flex-col gap-1">
            <div className="flex items-center gap-2">
              <Switch
                checked={row.original.enabled}
                onCheckedChange={() => void handleToggleEnabled(row.original)}
                disabled={!canManage || thisRowToggling || statusUnconfirmed}
                aria-label={row.original.displayName}
                title={
                  !canManage
                    ? m['settings.external_mcp.edit_disabled_title']()
                    : statusUnconfirmed
                      ? m['settings.external_mcp.status_unconfirmed']()
                      : undefined
                }
                data-testid="external-mcp-enabled-switch"
              />
              <Badge variant={row.original.enabled ? 'default' : 'secondary'}>
                {row.original.enabled
                  ? m['settings.external_mcp.status_enabled']()
                  : m['settings.external_mcp.status_disabled']()}
              </Badge>
            </div>
            {/* Every row carries the hint: the disable blast radius is
                  uniform here, unlike client-apps' single built-in row. */}
            <p
              className="max-w-xs whitespace-normal text-xs text-muted-foreground"
              data-testid="external-mcp-disable-hint"
            >
              {m['settings.external_mcp.disable_hint']()}
            </p>
            {statusUnconfirmed && (
              <div className="flex items-center gap-2">
                <span className="text-xs text-destructive" data-testid="external-mcp-status-error">
                  {m['settings.external_mcp.status_unconfirmed']()}
                </span>
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  onClick={() => void refetchRealStatus(row.original)}
                  data-testid="external-mcp-status-retry-button"
                >
                  {m['common.retry']()}
                </Button>
              </div>
            )}
          </div>
        )
      },
    },
    {
      id: 'actions',
      header: m['settings.external_mcp.column_actions'](),
      cell: ({ row }) => {
        // The unconfirmed lock covers the edit entry too: its PUT carries
        // `enabled` seeded from this untrusted row, so editing could
        // silently re-enable a resource the admin just disabled.
        const editLocked = statusErrorIds.includes(row.original.id)
        return (
          <div className="flex items-center gap-2">
            <Button
              variant="ghost"
              size="sm"
              disabled={!canManage || editLocked}
              title={
                !canManage
                  ? m['settings.external_mcp.edit_disabled_title']()
                  : editLocked
                    ? m['settings.external_mcp.status_unconfirmed']()
                    : undefined
              }
              onClick={() => {
                setEditTarget(row.original)
                setDialogOpen(true)
              }}
              data-testid={`external-mcp-row-${row.original.id}-edit-button`}
            >
              {m['common.edit']()}
            </Button>
            <Button
              variant="ghost"
              size="sm"
              disabled={!canManage}
              title={!canManage ? m['settings.external_mcp.edit_disabled_title']() : undefined}
              onClick={() => setDeleteTarget(row.original)}
              data-testid={`external-mcp-row-${row.original.id}-delete-button`}
            >
              {m['common.delete']()}
            </Button>
          </div>
        )
      },
    },
  ]

  return (
    <div className="space-y-4" data-testid="external-mcp-resources-panel">
      <div className="flex items-center justify-between gap-4">
        <p className="text-sm text-muted-foreground">
          {m['settings.external_mcp.panel_description']()}
        </p>
        <Button
          disabled={!canManage}
          onClick={() => {
            setEditTarget(null)
            setDialogOpen(true)
          }}
          data-testid="create-external-mcp-resource-button"
        >
          {m['settings.external_mcp.create']()}
        </Button>
      </div>

      <DataTable
        columns={columns}
        data={items}
        isLoading={isLoading}
        // List-level error only when nothing is renderable: a failed
        // post-toggle refetch keeps the table so the row can show its
        // inline unconfirmed/retry recovery instead of an error panel.
        error={data === undefined ? error : undefined}
        emptyMessage={m['settings.external_mcp.empty_list']()}
        data-testid="external-mcp-resources-list"
      />

      <ExternalMcpResourceDialog
        key={editTarget ? 'edit-' + editTarget.id : 'create'}
        open={dialogOpen}
        onOpenChange={setDialogOpen}
        realmId={realmId}
        mode={editTarget ? 'edit' : 'create'}
        item={editTarget ?? undefined}
        existingResourceUris={items.map((item) => item.resourceUri)}
        onSuccess={() => setDialogOpen(false)}
      />

      <ConfirmDialog
        open={deleteTarget !== null}
        onOpenChange={(open) => {
          if (!open) setDeleteTarget(null)
        }}
        title={m['settings.external_mcp.delete_title']()}
        description={m['settings.external_mcp.delete_description']({
          name: deleteTarget?.displayName ?? '',
        })}
        onConfirm={() => {
          if (deleteTarget)
            // React Query v5 rethrows after onError; catch so the failed
            // delete doesn't leak an unhandled rejection (onError already
            // toasts).
            void deleteMutate(deleteTarget)
              .then(() => setDeleteTarget(null))
              .catch(() => {})
        }}
        confirmLabel={m['common.delete']()}
        contentTestId="delete-confirmation-dialog"
        confirmTestId="confirm-delete-button"
        cancelTestId="cancel-delete-button"
      />
    </div>
  )
}
