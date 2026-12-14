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
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { BuiltinBadge } from '@/components/shared/builtin-badge'
import { Edit, Search, Trash2 } from 'lucide-react'
import type { PermissionResponse } from '@/lib/api-generated'
import { EditPermissionDialog } from './edit-permission-dialog'
import { DeletePermissionDialog } from './delete-permission-dialog'
import { useDialogManager } from '@/hooks/use-dialog-state'
import { m } from '@/paraglide/messages'
import { groupPermissionsByResource, permissionCountText } from '@/lib/permission-utils'

function permissionMatchesSearch(permission: PermissionResponse, search: string): boolean {
  const query = search.trim().toLowerCase()
  if (!query) return true
  return (
    permission.name.toLowerCase().includes(query) ||
    permission.resource.toLowerCase().includes(query) ||
    permission.action.toLowerCase().includes(query) ||
    (permission.description?.toLowerCase().includes(query) ?? false)
  )
}

function TableHeaders() {
  return (
    <TableRow>
      <TableHead>{m['permissions.table_name']()}</TableHead>
      <TableHead>{m['permissions.table_action']()}</TableHead>
      <TableHead>{m['permissions.table_description']()}</TableHead>
      <TableHead className="text-right">{m['permissions.table_actions']()}</TableHead>
    </TableRow>
  )
}

interface PermissionTableProps {
  permissions: PermissionResponse[]
  isLoading: boolean
  error: unknown
  /**
   * `permissions.manage` gate (permissions.md §6 按钮级控制): with view-only
   * access the list still renders but every write action stays disabled.
   */
  canManage: boolean
}

export function PermissionTable({
  permissions,
  isLoading,
  error,
  canManage,
}: PermissionTableProps) {
  const editDialog = useDialogManager<PermissionResponse>()
  const deleteDialog = useDialogManager<PermissionResponse>()
  const [search, setSearch] = useState('')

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
      <TableCell colSpan={4} className={`text-center py-8 ${className}`}>
        {message}
      </TableCell>
    </TableRow>
  )

  let body: ReactNode
  if (isLoading) {
    body = renderStateRow(m['permissions.loading'](), 'text-muted-foreground')
  } else if (error) {
    body = renderStateRow(m['permissions.error'](), 'text-destructive')
  } else if (permissions.length === 0) {
    body = renderStateRow(m['permissions.empty'](), 'text-muted-foreground')
  } else {
    const visible = permissions.filter((permission) => permissionMatchesSearch(permission, search))
    if (visible.length === 0) {
      body = renderStateRow(m['permissions.no_match'](), 'text-muted-foreground')
    } else {
      const grouped = groupPermissionsByResource(visible)
      const sortedResources = Array.from(grouped.keys()).sort((a, b) => a.localeCompare(b))
      body = sortedResources.flatMap((resource) => {
        const resourcePermissions = grouped
          .get(resource)!
          .slice()
          .sort((a, b) => a.action.localeCompare(b.action))
        return [
          <TableRow key={`group-${resource}`} className="bg-muted/50 hover:bg-muted/50">
            <TableCell colSpan={4} className="py-2">
              <div className="flex items-center gap-2">
                <Badge variant="outline" className="font-semibold">
                  {resource}
                </Badge>
                <span className="text-xs text-muted-foreground">
                  ({permissionCountText(resourcePermissions.length)})
                </span>
              </div>
            </TableCell>
          </TableRow>,
          ...resourcePermissions.map((permission) => (
            <TableRow key={permission.id}>
              <TableCell className="font-medium">
                <div className="flex items-center gap-2">
                  {permission.name}
                  <BuiltinBadge isBuiltin={permission.isBuiltin} />
                </div>
              </TableCell>
              <TableCell>
                <Badge variant="secondary">{permission.action}</Badge>
              </TableCell>
              <TableCell className="text-muted-foreground max-w-md truncate">
                {permission.description || '-'}
              </TableCell>
              <TableCell className="text-right">
                <div className="flex justify-end gap-2">
                  {!permission.isBuiltin && (
                    <>
                      <Button
                        variant="ghost"
                        size="icon"
                        onClick={() => handleEdit(permission)}
                        disabled={!canManage}
                        data-testid={`permission-edit-button-${permission.id}`}
                      >
                        <Edit className="h-4 w-4" />
                      </Button>
                      <Button
                        variant="ghost"
                        size="icon"
                        onClick={() => handleDelete(permission)}
                        disabled={!canManage}
                        data-testid={`permission-delete-button-${permission.id}`}
                      >
                        <Trash2 className="h-4 w-4 text-destructive" />
                      </Button>
                    </>
                  )}
                </div>
              </TableCell>
            </TableRow>
          )),
        ]
      })
    }
  }

  return (
    <>
      {permissions.length > 0 && !isLoading && !error && (
        <div className="mb-4 max-w-sm relative">
          <Search className="absolute left-2.5 top-1/2 h-4 w-4 -translate-y-1/2 text-muted-foreground" />
          <Input
            value={search}
            onChange={(event) => setSearch(event.target.value)}
            placeholder={m['permissions.search_placeholder']()}
            className="pl-8"
            data-testid="permissions-search-input"
          />
        </div>
      )}

      <div className="rounded-md border" data-testid="permissions-table">
        <Table>
          <TableHeader>
            <TableHeaders />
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
    </>
  )
}
