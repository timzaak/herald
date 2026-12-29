import { useState } from 'react'
import type { ReactNode } from 'react'
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from '@/components/ui/table'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger } from '@/components/ui/tooltip'
import { BuiltinBadge } from '@/components/shared/builtin-badge'
import { RetryAlert } from '@/components/shared'
import { Edit, Search, Trash2 } from 'lucide-react'
import type { PermissionResponse } from '@/lib/api-generated'
import { EditPermissionDialog } from './edit-permission-dialog'
import { DeletePermissionDialog } from './delete-permission-dialog'
import { useDialogManager } from '@/hooks/use-dialog-state'
import { m } from '@/paraglide/messages'
import { groupPermissionsByResource, permissionMatchesSearch } from '@/lib/permission-utils'
import { cn } from '@/lib/utils'

type ScopeFilter = 'all' | 'custom' | 'builtin'

function permissionMatchesScope(permission: PermissionResponse, scope: ScopeFilter): boolean {
  if (scope === 'custom') return !permission.isBuiltin
  if (scope === 'builtin') return permission.isBuiltin
  return true
}

interface PermissionChipProps {
  permission: PermissionResponse
  canManage: boolean
  onEdit: (permission: PermissionResponse) => void
  onDelete: (permission: PermissionResponse) => void
}

function PermissionChip({ permission, canManage, onEdit, onDelete }: PermissionChipProps) {
  const chip = (
    <div
      className={cn(
        'inline-flex items-center gap-1.5 rounded-md border px-2.5 py-1 text-xs transition-colors',
        permission.isBuiltin
          ? 'border-border bg-muted/60 text-foreground'
          : 'border-input bg-card text-foreground shadow-2xs'
      )}
      data-testid={`permission-chip-${permission.id}`}
    >
      <span className="font-mono font-medium">{permission.action}</span>
      {!permission.isBuiltin && (
        <span className="ml-0.5 inline-flex items-center gap-0.5 border-l border-border pl-1">
          <Button
            type="button"
            variant="ghost"
            size="icon-xs"
            className="text-muted-foreground hover:text-foreground"
            onClick={() => onEdit(permission)}
            disabled={!canManage}
            aria-label={m['permissions.edit_permission']({ name: permission.name })}
            data-testid={`permission-edit-button-${permission.id}`}
          >
            <Edit className="h-3 w-3" />
          </Button>
          <Button
            type="button"
            variant="ghost"
            size="icon-xs"
            className="text-muted-foreground hover:text-destructive"
            onClick={() => onDelete(permission)}
            disabled={!canManage}
            aria-label={m['permissions.delete_permission']({ name: permission.name })}
            data-testid={`permission-delete-button-${permission.id}`}
          >
            <Trash2 className="h-3 w-3 text-destructive" />
          </Button>
        </span>
      )}
    </div>
  )

  return (
    <Tooltip>
      <TooltipTrigger asChild>{chip}</TooltipTrigger>
      <TooltipContent side="top" className="space-y-1">
        <div className="flex items-center gap-2">
          <span className="font-mono font-semibold">{permission.name}</span>
          <BuiltinBadge isBuiltin={permission.isBuiltin} />
        </div>
        {permission.description && (
          <p className="text-muted-foreground">{permission.description}</p>
        )}
      </TooltipContent>
    </Tooltip>
  )
}

interface PermissionTableProps {
  permissions: PermissionResponse[]
  isLoading: boolean
  error: unknown
  onRetry: () => void
  onCreatePermission?: () => void
  /** permissions.manage gate: view-only access renders the list but disables every write action. */
  canManage: boolean
}

export function PermissionTable({
  permissions,
  isLoading,
  error,
  onRetry,
  onCreatePermission,
  canManage,
}: PermissionTableProps) {
  const editDialog = useDialogManager<PermissionResponse>()
  const deleteDialog = useDialogManager<PermissionResponse>()
  const [search, setSearch] = useState('')
  const [scope, setScope] = useState<ScopeFilter>('all')

  const customCount = permissions.filter((p) => !p.isBuiltin).length
  const builtinCount = permissions.length - customCount

  const handleEdit = (permission: PermissionResponse) => {
    editDialog.open(permission)
  }

  const handleDelete = (permission: PermissionResponse) => {
    if (permission.isBuiltin) {
      return
    }
    deleteDialog.open(permission)
  }

  const renderStateRow = (message: string, className: string) => (
    <TableRow>
      <TableCell colSpan={2} className={`py-8 text-center ${className}`}>
        {message}
      </TableCell>
    </TableRow>
  )

  let body: ReactNode
  if (isLoading) {
    body = renderStateRow(m['permissions.loading'](), 'text-muted-foreground')
  } else if (error) {
    body = (
      <TableRow>
        <TableCell colSpan={2} className="py-8 text-center">
          <RetryAlert message={m['permissions.error']()} onRetry={onRetry} variant="outline" />
        </TableCell>
      </TableRow>
    )
  } else if (permissions.length === 0) {
    body = (
      <TableRow>
        <TableCell colSpan={2} className="py-8 text-center text-muted-foreground">
          <p>{m['permissions.empty']()}</p>
          {onCreatePermission && (
            <Button
              className="mt-3"
              variant="outline"
              size="sm"
              onClick={onCreatePermission}
              data-testid="permissions-empty-create-button"
            >
              {m['permissions.add_button_short']()}
            </Button>
          )}
        </TableCell>
      </TableRow>
    )
  } else {
    const visible = permissions.filter(
      (permission) =>
        permissionMatchesScope(permission, scope) && permissionMatchesSearch(permission, search)
    )
    if (visible.length === 0) {
      const emptyMessage =
        scope === 'custom' && !search.trim()
          ? m['permissions.custom_empty']()
          : m['permissions.no_match']()
      body = renderStateRow(emptyMessage, 'text-muted-foreground')
    } else {
      const grouped = groupPermissionsByResource(visible)
      const sortedResources = Array.from(grouped.keys()).sort((a, b) => a.localeCompare(b))
      body = sortedResources.map((resource) => {
        const resourcePermissions = grouped
          .get(resource)!
          .slice()
          .sort((a, b) => a.action.localeCompare(b.action))
        const allBuiltin = resourcePermissions.every((p) => p.isBuiltin)

        return (
          <TableRow key={resource} data-testid={`permission-resource-row-${resource}`}>
            <TableCell className="w-56 align-top py-3">
              <div className="flex items-center gap-2">
                <span className="font-mono text-sm font-medium text-foreground">{resource}</span>
                <span className="text-xs tabular-nums text-muted-foreground">
                  {resourcePermissions.length}
                </span>
                {allBuiltin && <BuiltinBadge isBuiltin />}
              </div>
            </TableCell>
            <TableCell className="py-2.5">
              <div className="flex flex-wrap items-center gap-1.5">
                {resourcePermissions.map((permission) => (
                  <PermissionChip
                    key={permission.id}
                    permission={permission}
                    canManage={canManage}
                    onEdit={handleEdit}
                    onDelete={handleDelete}
                  />
                ))}
              </div>
            </TableCell>
          </TableRow>
        )
      })
    }
  }

  const scopeOptions: { value: ScopeFilter; label: string; count: number }[] = [
    { value: 'all', label: m['permissions.filter_all'](), count: permissions.length },
    { value: 'custom', label: m['permissions.filter_custom'](), count: customCount },
    { value: 'builtin', label: m['permissions.filter_builtin'](), count: builtinCount },
  ]

  return (
    <TooltipProvider delayDuration={200}>
      {permissions.length > 0 && !isLoading && !error && (
        <div className="mb-4 flex flex-wrap items-center justify-between gap-3">
          <div className="relative w-full max-w-xs">
            <Search className="absolute left-2.5 top-1/2 h-4 w-4 -translate-y-1/2 text-muted-foreground" />
            <Input
              value={search}
              onChange={(event) => setSearch(event.target.value)}
              placeholder={m['permissions.search_placeholder']()}
              className="h-9 pl-8"
              data-testid="permissions-search-input"
            />
          </div>

          <div
            className="inline-flex items-center rounded-lg bg-muted p-0.5 text-xs"
            role="group"
            data-testid="permissions-scope-filter"
          >
            {scopeOptions.map((option) => {
              const active = scope === option.value
              return (
                <button
                  key={option.value}
                  type="button"
                  onClick={() => setScope(option.value)}
                  className={cn(
                    'inline-flex items-center gap-1.5 rounded-md px-2.5 py-1 font-medium transition-colors',
                    active
                      ? 'bg-card text-foreground shadow-2xs'
                      : 'text-muted-foreground hover:text-foreground'
                  )}
                  aria-pressed={active}
                  data-testid={`permissions-filter-${option.value}`}
                >
                  <span>{option.label}</span>
                  <span className="tabular-nums text-[11px] opacity-75">{option.count}</span>
                </button>
              )
            })}
          </div>
        </div>
      )}

      <div className="rounded-md border" data-testid="permissions-table">
        <Table>
          <TableHeader>
            <TableRow>
              <TableHead className="w-56">{m['permissions.table_resource']()}</TableHead>
              <TableHead>{m['permissions.table_permissions']()}</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>{body}</TableBody>
        </Table>
      </div>

      {editDialog.selectedItem && (
        <EditPermissionDialog
          open={editDialog.isOpen}
          onOpenChange={editDialog.onOpenChange}
          permission={editDialog.selectedItem}
          realmId={editDialog.selectedItem.realmId}
        />
      )}

      {deleteDialog.selectedItem && (
        <DeletePermissionDialog
          open={deleteDialog.isOpen}
          onOpenChange={deleteDialog.onOpenChange}
          permission={deleteDialog.selectedItem}
          realmId={deleteDialog.selectedItem.realmId}
        />
      )}
    </TooltipProvider>
  )
}
