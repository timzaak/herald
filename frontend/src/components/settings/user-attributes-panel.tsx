import { useMemo, useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { toast } from 'sonner'
import { type ColumnDef } from '@tanstack/react-table'
import { Button } from '@/components/ui/button'
import { Badge } from '@/components/ui/badge'
import { DataTable, ConfirmDialog } from '@/components/shared'
import { m } from '@/paraglide/messages'
import { deleteUserAttributeDefinition, type UserAttributeDefinitionDto } from '@/lib/api-generated'
import {
  userAttributeDefinitionsQueryOptions,
  invalidateUserAttributeCaches,
} from '@/data/query-options'
import { getErrorMessage } from '@/lib/error-utils'
import { AttributeDefinitionDialog } from './attribute-definition-dialog'

/**
 * Settings "User Attributes" tab (user-attributes, US-UA-001): a
 * self-contained panel — its own query family and mutations, so the page's
 * shared config queries stay untouched (LegalAgreementTab pattern). The
 * validation summary column compresses the declared rules into one line;
 * the three switch columns show the visibility/shape flags as badges.
 */

interface UserAttributesPanelProps {
  realmId: string
  canManage: boolean
}

function validationSummary(definition: UserAttributeDefinitionDto): string {
  const parts: string[] = []
  if (definition.required) parts.push(m['user_attributes.summary_required']())
  if (definition.maxLength != null) {
    parts.push(m['user_attributes.summary_max_length']({ max: definition.maxLength }))
  }
  if (definition.enumOptions != null) {
    parts.push(m['user_attributes.summary_enum']({ count: definition.enumOptions.length }))
  }
  if (definition.regex != null && definition.regex.length > 0) {
    parts.push(m['user_attributes.summary_regex']())
  }
  return parts.length > 0 ? parts.join(' · ') : m['user_attributes.summary_none']()
}

export function UserAttributesPanel({ realmId, canManage }: UserAttributesPanelProps) {
  const queryClient = useQueryClient()
  const { data, isLoading, error } = useQuery(userAttributeDefinitionsQueryOptions(realmId))
  const [dialogOpen, setDialogOpen] = useState(false)
  const [editTarget, setEditTarget] = useState<UserAttributeDefinitionDto | null>(null)
  const [deleteTarget, setDeleteTarget] = useState<UserAttributeDefinitionDto | null>(null)

  const deleteMutation = useMutation({
    mutationFn: async (name: string) => {
      const response = await deleteUserAttributeDefinition({ path: { attributeName: name } })
      if (response.error) throw response.error
      return response.data
    },
    onSuccess: () => {
      // Value faces embed definition fields in their entries — a deleted
      // definition must not keep rendering from the per-user value caches
      // for the staleTime window (save would hit attribute_undeclared).
      invalidateUserAttributeCaches(queryClient, realmId)
      toast.success(m['user_attributes.definition_deleted']())
      setDeleteTarget(null)
    },
    onError: (mutationError) => {
      toast.error(getErrorMessage(mutationError))
    },
  })

  const columns = useMemo<ColumnDef<UserAttributeDefinitionDto>[]>(() => {
    return [
      {
        id: 'displayName',
        accessorKey: 'displayName',
        header: m['user_attributes.column_display_name'](),
        cell: ({ row }) => (
          <span className="font-medium" data-testid={'attribute-row-' + row.original.name}>
            {row.original.displayName}
          </span>
        ),
      },
      {
        id: 'name',
        accessorKey: 'name',
        header: m['user_attributes.column_name'](),
        cell: ({ row }) => <span className="font-mono text-xs">{row.original.name}</span>,
      },
      {
        id: 'valueType',
        accessorKey: 'valueType',
        header: m['user_attributes.column_value_type'](),
        cell: ({ row }) => <span className="text-sm">{row.original.valueType}</span>,
        meta: { hiddenOnMobile: true },
      },
      {
        id: 'validation',
        header: m['user_attributes.column_validation'](),
        cell: ({ row }) => (
          <span className="text-xs text-muted-foreground">{validationSummary(row.original)}</span>
        ),
        meta: { hiddenOnMobile: true },
      },
      {
        id: 'multiValue',
        accessorKey: 'multiValue',
        header: m['user_attributes.column_multi_value'](),
        cell: ({ row }) => <FlagBadge value={row.original.multiValue} />,
        meta: { hiddenOnMobile: true },
      },
      {
        id: 'selfEditable',
        accessorKey: 'selfEditable',
        header: m['user_attributes.column_self_editable'](),
        cell: ({ row }) => <FlagBadge value={row.original.selfEditable} />,
      },
      {
        id: 'thirdPartyVisible',
        accessorKey: 'thirdPartyVisible',
        header: m['user_attributes.column_third_party_visible'](),
        cell: ({ row }) => <FlagBadge value={row.original.thirdPartyVisible} />,
        meta: { hiddenOnMobile: true },
      },
      {
        id: 'actions',
        header: m['user_attributes.column_actions'](),
        cell: ({ row }) => (
          <div className="flex items-center gap-2">
            <Button
              variant="ghost"
              size="sm"
              disabled={!canManage}
              onClick={() => {
                setEditTarget(row.original)
                setDialogOpen(true)
              }}
              data-testid={'attribute-row-' + row.original.name + '-edit-button'}
            >
              {m['common.edit']()}
            </Button>
            <Button
              variant="ghost"
              size="sm"
              disabled={!canManage}
              onClick={() => setDeleteTarget(row.original)}
              data-testid={'attribute-row-' + row.original.name + '-delete-button'}
            >
              {m['common.delete']()}
            </Button>
          </div>
        ),
      },
    ]
  }, [canManage])

  return (
    <div className="space-y-4" data-testid="user-attributes-panel">
      <div className="flex items-center justify-between gap-4">
        <p className="text-sm text-muted-foreground">{m['user_attributes.panel_description']()}</p>
        <Button
          disabled={!canManage}
          onClick={() => {
            setEditTarget(null)
            setDialogOpen(true)
          }}
          data-testid="create-attribute-button"
        >
          {m['user_attributes.create']()}
        </Button>
      </div>

      <DataTable
        columns={columns}
        data={data ?? []}
        isLoading={isLoading}
        error={error}
        emptyMessage={m['user_attributes.empty_list']()}
        data-testid="attribute-definition-list"
      />

      <AttributeDefinitionDialog
        key={editTarget ? 'edit-' + editTarget.name : 'create'}
        open={dialogOpen}
        onOpenChange={setDialogOpen}
        realmId={realmId}
        mode={editTarget ? 'edit' : 'create'}
        definition={editTarget ?? undefined}
        onSuccess={() => setDialogOpen(false)}
      />

      <ConfirmDialog
        open={deleteTarget !== null}
        onOpenChange={(open) => {
          if (!open) setDeleteTarget(null)
        }}
        title={m['user_attributes.delete_title']()}
        description={m['user_attributes.delete_description']({
          name: deleteTarget?.displayName ?? '',
        })}
        onConfirm={() => {
          if (deleteTarget)
            // mutateAsync re-throws after onError (React Query v5) — catch
            // so a failed delete (e.g. concurrently removed) doesn't leak
            // an unhandled rejection; onError already toasts.
            void deleteMutation.mutateAsync(deleteTarget.name).catch(() => {})
        }}
        confirmLabel={m['common.delete']()}
        isPending={deleteMutation.isPending}
        contentTestId="delete-attribute-dialog"
        confirmTestId="confirm-delete-attribute-button"
        cancelTestId="cancel-delete-attribute-button"
      />
    </div>
  )
}

function FlagBadge({ value }: { value: boolean }) {
  return value ? (
    <Badge variant="default">{m['common.yes']()}</Badge>
  ) : (
    <Badge variant="secondary">{m['common.no']()}</Badge>
  )
}
