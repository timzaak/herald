import { useEffect, useMemo, useState } from 'react'
import { useMutation, useQueries, useQueryClient } from '@tanstack/react-query'
import { toast } from 'sonner'
import {
  AlertTriangle,
  Check,
  Edit,
  Loader2,
  Lock,
  Plus,
  Search,
  Shield,
  Trash2,
} from 'lucide-react'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Input } from '@/components/ui/input'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger } from '@/components/ui/tooltip'
import { BuiltinBadge } from '@/components/shared/builtin-badge'
import { RetryAlert } from '@/components/shared'
import { EditRoleDialog } from './edit-role-dialog'
import { DeleteRoleDialog } from './delete-role-dialog'
import { CreatePermissionDialog } from '@/components/permissions/create-permission-dialog'
import {
  assignPermissionToRole,
  removePermissionFromRole,
  type PermissionResponse,
  type RoleResponse,
} from '@/lib/api-generated'
import { ADMIN_WEB_CONSOLE_CLIENT_ID } from '@/lib/constants/auth-constants'
import {
  adminPermissionsQueryOptions,
  queryKeys,
  rolePermissionsQueryOptions,
} from '@/data/query-options'
import { useDialogManager } from '@/hooks/use-dialog-state'
import { useRealmId } from '@/stores/auth-store'
import { groupPermissionsByResource, permissionMatchesSearch } from '@/lib/permission-utils'
import { getErrorMessage } from '@/lib/error-utils'
import { cn } from '@/lib/utils'
import { m } from '@/paraglide/messages'

type MatrixFilter = 'all' | 'assigned' | 'unassigned'

function ClientBadge({
  role,
  clientNames,
}: {
  role: RoleResponse
  clientNames?: Record<string, string>
}) {
  const label =
    role.clientId === ADMIN_WEB_CONSOLE_CLIENT_ID
      ? m['shared.role_group_console']()
      : (clientNames?.[role.clientId] ?? role.clientId)
  return (
    <Badge variant="outline" className="text-[11px] font-normal" title={role.clientId}>
      {label}
    </Badge>
  )
}

interface RolePermissionMatrixProps {
  realmId: string
  role: RoleResponse
  canManagePermissions: boolean
  canCreatePermissions: boolean
}

function RolePermissionMatrix({
  realmId,
  role,
  canManagePermissions,
  canCreatePermissions,
}: RolePermissionMatrixProps) {
  const queryClient = useQueryClient()
  const [search, setSearch] = useState('')
  const [filter, setFilter] = useState<MatrixFilter>('all')
  const [createPermissionOpen, setCreatePermissionOpen] = useState(false)

  const { allPermissions, assignedPermissionIds, isLoading } = useQueries({
    queries: [adminPermissionsQueryOptions(realmId), rolePermissionsQueryOptions(realmId, role.id)],
    combine: (queries) => {
      const [perms, rolePerms] = queries
      return {
        allPermissions: perms.data ?? [],
        assignedPermissionIds: (rolePerms.data ?? []).map((p: PermissionResponse) => p.id),
        isLoading: perms.isLoading || rolePerms.isLoading,
      }
    },
  })

  const [localAssignedIds, setLocalAssignedIds] = useState<string[]>(assignedPermissionIds)

  const assignedKey = useMemo(
    () => `${role.id}:${assignedPermissionIds.slice().sort().join(',')}`,
    [role.id, assignedPermissionIds]
  )
  useEffect(() => {
    setLocalAssignedIds(assignedPermissionIds)
    // eslint-disable-next-line react-hooks/exhaustive-deps -- synced via stable assignedKey
  }, [assignedKey])

  const savedSet = useMemo(() => new Set(assignedPermissionIds), [assignedPermissionIds])
  const localSet = useMemo(() => new Set(localAssignedIds), [localAssignedIds])

  const addedIds = localAssignedIds.filter((id) => !savedSet.has(id))
  const removedIds = assignedPermissionIds.filter((id) => !localSet.has(id))
  const hasChanges = addedIds.length > 0 || removedIds.length > 0

  const isLocked = (permission: PermissionResponse) =>
    role.isBuiltin && permission.isBuiltin && savedSet.has(permission.id)

  const togglePermission = (permission: PermissionResponse) => {
    if (!canManagePermissions || isLocked(permission)) return
    setLocalAssignedIds((prev) =>
      prev.includes(permission.id)
        ? prev.filter((id) => id !== permission.id)
        : [...prev, permission.id]
    )
  }

  const toggleResourceGroup = (resourcePermissions: PermissionResponse[], checkAll: boolean) => {
    if (!canManagePermissions) return
    const mutableIds = resourcePermissions
      .filter((permission) => !isLocked(permission))
      .map((permission) => permission.id)
    if (mutableIds.length === 0) return

    setLocalAssignedIds((prev) => {
      if (checkAll) {
        return Array.from(new Set([...prev, ...mutableIds]))
      }
      const removeSet = new Set(mutableIds)
      return prev.filter((id) => !removeSet.has(id))
    })
  }

  const saveMutation = useMutation({
    mutationFn: async () => {
      const assignRequests = addedIds.map((permissionId) =>
        assignPermissionToRole({
          path: { roleId: role.id },
          body: { permissionId },
        }).then((response) => {
          if (response.error) throw response.error
          return response.data
        })
      )

      const removeRequests = removedIds.map((permissionId) =>
        removePermissionFromRole({
          path: { roleId: role.id, permissionId },
        }).then((response) => {
          if (response.error) throw response.error
          return response.data
        })
      )

      await Promise.all([...assignRequests, ...removeRequests])
      return { assigned: addedIds.length, removed: removedIds.length }
    },
    onSuccess: async (result) => {
      const parts: string[] = []
      if (result.assigned > 0)
        parts.push(m['roles.permissions_assigned_count']({ count: result.assigned }))
      if (result.removed > 0)
        parts.push(m['roles.permissions_removed_count']({ count: result.removed }))
      toast.success(m['roles.permissions_saved']({ details: parts.join(', ') }))
      await queryClient.invalidateQueries({
        queryKey: queryKeys.rolePermissions(realmId, role.id),
      })
    },
    onError: (error: unknown) => {
      toast.error(m['roles.permissions_save_failed']({ message: getErrorMessage(error) }))
    },
  })

  const visiblePermissions = useMemo(() => {
    return allPermissions.filter((permission) => {
      if (filter === 'assigned' && !localSet.has(permission.id)) return false
      if (filter === 'unassigned' && localSet.has(permission.id)) return false
      return permissionMatchesSearch(permission, search)
    })
  }, [allPermissions, filter, localSet, search])

  const grouped = useMemo(
    () => groupPermissionsByResource(visiblePermissions),
    [visiblePermissions]
  )
  const sortedResources = useMemo(
    () => Array.from(grouped.keys()).sort((a, b) => a.localeCompare(b)),
    [grouped]
  )

  const assignedCount = localAssignedIds.length
  const unassignedCount = Math.max(0, allPermissions.length - assignedCount)

  const filterOptions: { value: MatrixFilter; label: string; count: number }[] = [
    { value: 'all', label: m['roles.filter_all'](), count: allPermissions.length },
    { value: 'assigned', label: m['roles.filter_assigned'](), count: assignedCount },
    { value: 'unassigned', label: m['roles.filter_unassigned'](), count: unassignedCount },
  ]

  return (
    <TooltipProvider delayDuration={200}>
      <div className="space-y-4" data-testid="role-permission-matrix">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex flex-wrap items-center gap-2">
            <div className="relative w-56">
              <Search className="absolute left-2.5 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-muted-foreground" />
              <Input
                value={search}
                onChange={(event) => setSearch(event.target.value)}
                placeholder={m['roles.permissions_search_placeholder']()}
                className="h-8 pl-8 text-xs"
                data-testid="role-permissions-search"
              />
            </div>

            <div
              className="inline-flex items-center rounded-lg bg-muted p-0.5 text-xs"
              role="group"
            >
              {filterOptions.map((option) => {
                const active = filter === option.value
                return (
                  <button
                    key={option.value}
                    type="button"
                    onClick={() => setFilter(option.value)}
                    className={cn(
                      'inline-flex items-center gap-1 rounded-md px-2 py-1 font-medium transition-colors',
                      active
                        ? 'bg-card text-foreground shadow-2xs'
                        : 'text-muted-foreground hover:text-foreground'
                    )}
                    aria-pressed={active}
                    data-testid={`role-permissions-filter-${option.value}`}
                  >
                    <span>{option.label}</span>
                    <span className="tabular-nums text-[11px] opacity-75">{option.count}</span>
                  </button>
                )
              })}
            </div>
          </div>

          {canCreatePermissions && canManagePermissions && (
            <Button
              type="button"
              variant="outline"
              size="sm"
              className="h-8 text-xs"
              onClick={() => setCreatePermissionOpen(true)}
              disabled={saveMutation.isPending}
              data-testid="role-permissions-create-button"
            >
              <Plus className="mr-1 h-3.5 w-3.5" />
              {m['roles.add_permission']()}
            </Button>
          )}
        </div>

        {role.isBuiltin && (
          <Alert variant="default" className="py-2.5">
            <AlertTriangle className="h-4 w-4" />
            <AlertDescription className="text-xs">
              {m['roles.builtin_permission_alert']()}
            </AlertDescription>
          </Alert>
        )}

        {!canManagePermissions && (
          <p className="text-xs text-muted-foreground">{m['roles.permissions_readonly_hint']()}</p>
        )}

        <div className="rounded-md border divide-y">
          {isLoading ? (
            <div className="flex items-center justify-center gap-2 py-10 text-sm text-muted-foreground">
              <Loader2 className="h-4 w-4 animate-spin" />
              <span>{m['permissions.loading']()}</span>
            </div>
          ) : allPermissions.length === 0 ? (
            <div className="flex flex-col items-center justify-center py-10 text-sm text-muted-foreground">
              <Shield className="mb-2 h-8 w-8 opacity-40" />
              <span>{m['roles.no_permissions_available']()}</span>
            </div>
          ) : sortedResources.length === 0 ? (
            <div className="py-10 text-center text-sm text-muted-foreground">
              {m['roles.permissions_no_match']()}
            </div>
          ) : (
            sortedResources.map((resource) => {
              const resourcePermissions = grouped
                .get(resource)!
                .slice()
                .sort((a, b) => a.action.localeCompare(b.action))
              const mutablePerms = resourcePermissions.filter((p) => !isLocked(p))
              const checkedCount = resourcePermissions.filter((p) => localSet.has(p.id)).length
              const mutableCheckedCount = mutablePerms.filter((p) => localSet.has(p.id)).length
              const allMutableChecked =
                mutablePerms.length > 0 && mutableCheckedCount === mutablePerms.length
              const someMutableChecked = mutableCheckedCount > 0 && !allMutableChecked

              return (
                <div
                  key={resource}
                  className="flex flex-col gap-2 px-3.5 py-2.5 sm:flex-row sm:items-center sm:gap-4"
                  data-testid={`matrix-resource-${resource}`}
                >
                  <div className="flex w-48 shrink-0 items-center gap-2">
                    {canManagePermissions && (
                      <Checkbox
                        checked={
                          allMutableChecked ? true : someMutableChecked ? 'indeterminate' : false
                        }
                        onCheckedChange={(checked) =>
                          toggleResourceGroup(resourcePermissions, checked === true)
                        }
                        disabled={saveMutation.isPending || mutablePerms.length === 0}
                        aria-label={`${resource} ${m['roles.permissions_select_all']()}`}
                      />
                    )}
                    <span className="truncate font-mono text-xs font-medium text-foreground">
                      {resource}
                    </span>
                    <span className="ml-auto text-[11px] tabular-nums text-muted-foreground">
                      {checkedCount}/{resourcePermissions.length}
                    </span>
                  </div>

                  <div className="flex flex-1 flex-wrap items-center gap-1.5">
                    {resourcePermissions.map((permission) => {
                      const checked = localSet.has(permission.id)
                      const locked = isLocked(permission)
                      const wasSaved = savedSet.has(permission.id)
                      const dirty = checked !== wasSaved

                      const chipButton = (
                        <button
                          type="button"
                          role="checkbox"
                          aria-checked={checked}
                          onClick={() => togglePermission(permission)}
                          disabled={!canManagePermissions || locked || saveMutation.isPending}
                          data-testid={`matrix-permission-${permission.id}`}
                          className={cn(
                            'inline-flex items-center gap-1.5 rounded-md border px-2.5 py-1 text-xs font-mono transition-colors',
                            checked
                              ? 'border-primary bg-primary text-primary-foreground'
                              : 'border-input bg-card text-foreground hover:bg-muted/70',
                            dirty && 'ring-2 ring-ring/60 ring-offset-1',
                            (!canManagePermissions || locked) && 'cursor-not-allowed opacity-75'
                          )}
                        >
                          {locked ? (
                            <Lock className="h-3 w-3 shrink-0 opacity-80" />
                          ) : checked ? (
                            <Check className="h-3 w-3 shrink-0" />
                          ) : null}
                          <span>{permission.action}</span>
                        </button>
                      )

                      return (
                        <Tooltip key={permission.id}>
                          <TooltipTrigger asChild>{chipButton}</TooltipTrigger>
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
                    })}
                  </div>
                </div>
              )
            })
          )}
        </div>

        {hasChanges && (
          <div
            className="flex flex-wrap items-center justify-between gap-3 rounded-md border bg-muted/50 px-4 py-2.5"
            data-testid="role-permissions-save-bar"
          >
            <span className="text-xs font-medium text-foreground tabular-nums">
              {m['roles.unsaved_changes']({
                added: addedIds.length,
                removed: removedIds.length,
              })}
            </span>
            <div className="flex items-center gap-2">
              <Button
                type="button"
                variant="outline"
                size="sm"
                onClick={() => setLocalAssignedIds(assignedPermissionIds)}
                disabled={saveMutation.isPending}
                data-testid="role-permissions-reset-button"
              >
                {m['roles.reset_changes']()}
              </Button>
              <Button
                type="button"
                size="sm"
                onClick={() => saveMutation.mutate()}
                disabled={saveMutation.isPending}
                data-testid="role-permissions-save-button"
              >
                {saveMutation.isPending ? (
                  <>
                    <Loader2 className="mr-1.5 h-3.5 w-3.5 animate-spin" />
                    {m['shared.saving']()}
                  </>
                ) : (
                  m['shared.save_changes']()
                )}
              </Button>
            </div>
          </div>
        )}

        <CreatePermissionDialog
          open={createPermissionOpen}
          onOpenChange={setCreatePermissionOpen}
          realmId={realmId}
          allPermissions={allPermissions}
          onPermissionCreated={(permission) => {
            setLocalAssignedIds((prev) =>
              prev.includes(permission.id) ? prev : [...prev, permission.id]
            )
          }}
        />
      </div>
    </TooltipProvider>
  )
}

interface RolesWorkspaceProps {
  roles: RoleResponse[]
  isLoading: boolean
  error: unknown
  onRetry: () => void
  onCreateRole?: () => void
  clientNames?: Record<string, string>
  canManage: boolean
  canManagePermissions: boolean
  canCreatePermissions: boolean
}

export function RolesWorkspace({
  roles,
  isLoading,
  error,
  onRetry,
  onCreateRole,
  clientNames,
  canManage,
  canManagePermissions,
  canCreatePermissions,
}: RolesWorkspaceProps) {
  const realmId = useRealmId()
  const editDialog = useDialogManager<RoleResponse>()
  const deleteDialog = useDialogManager<RoleResponse>()
  const [selectedRoleId, setSelectedRoleId] = useState<string | null>(null)
  const [roleSearch, setRoleSearch] = useState('')

  const effectiveSelectedId = useMemo(() => {
    if (selectedRoleId && roles.some((r) => r.id === selectedRoleId)) {
      return selectedRoleId
    }
    return roles[0]?.id ?? null
  }, [roles, selectedRoleId])

  const selectedRole = useMemo(
    () => roles.find((r) => r.id === effectiveSelectedId) ?? null,
    [roles, effectiveSelectedId]
  )

  const filteredRoles = useMemo(() => {
    const query = roleSearch.trim().toLowerCase()
    if (!query) return roles
    return roles.filter(
      (role) =>
        role.name.toLowerCase().includes(query) ||
        (role.description?.toLowerCase().includes(query) ?? false) ||
        role.clientId.toLowerCase().includes(query)
    )
  }, [roles, roleSearch])

  if (isLoading) {
    return (
      <div className="rounded-lg border bg-card py-12 text-center text-sm text-muted-foreground">
        {m['roles.loading']()}
      </div>
    )
  }

  if (error) {
    return (
      <div className="rounded-lg border bg-card py-12 text-center text-sm text-destructive">
        <RetryAlert message={m['roles.error']()} onRetry={onRetry} />
      </div>
    )
  }

  if (roles.length === 0) {
    return (
      <div className="rounded-lg border bg-card py-12 text-center text-sm text-muted-foreground">
        <p>{m['roles.empty']()}</p>
        {onCreateRole && (
          <Button className="mt-3" onClick={onCreateRole} data-testid="roles-empty-create-button">
            <Plus className="mr-2 h-4 w-4" />
            {m['roles.add_button_short']()}
          </Button>
        )}
      </div>
    )
  }

  return (
    <>
      <div
        className="grid grid-cols-1 gap-4 lg:grid-cols-[280px_1fr]"
        data-testid="roles-workspace"
      >
        <div className="flex flex-col rounded-lg border bg-card" data-testid="role-list">
          <div className="border-b p-2.5">
            <div className="relative">
              <Search className="absolute left-2.5 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-muted-foreground" />
              <Input
                value={roleSearch}
                onChange={(event) => setRoleSearch(event.target.value)}
                placeholder={m['roles.search_roles']()}
                className="h-8 pl-8 text-xs"
                data-testid="roles-search-input"
              />
            </div>
          </div>

          <div className="divide-y max-h-[640px] overflow-y-auto">
            {filteredRoles.length === 0 ? (
              <div className="py-8 text-center text-xs text-muted-foreground">
                {m['shared.no_roles_found']()}
              </div>
            ) : (
              filteredRoles.map((role) => {
                const isSelected = role.id === effectiveSelectedId
                return (
                  <button
                    key={role.id}
                    type="button"
                    onClick={() => setSelectedRoleId(role.id)}
                    data-testid={`role-list-item-${role.id}`}
                    aria-current={isSelected ? 'true' : undefined}
                    className={cn(
                      'w-full px-3.5 py-3 text-left transition-colors hover:bg-muted/50',
                      isSelected && 'bg-muted/80 border-l-2 border-l-primary'
                    )}
                  >
                    <div className="flex items-center gap-1.5">
                      <span className="truncate text-sm font-medium text-foreground">
                        {role.name}
                      </span>
                      <BuiltinBadge isBuiltin={role.isBuiltin} />
                    </div>
                    <div className="mt-1 flex items-center gap-1.5">
                      <ClientBadge role={role} clientNames={clientNames} />
                    </div>
                    {role.description && (
                      <p className="mt-1 line-clamp-1 text-xs text-muted-foreground">
                        {role.description}
                      </p>
                    )}
                  </button>
                )
              })
            )}
          </div>
        </div>

        <div className="min-w-0 rounded-lg border bg-card p-5" data-testid="role-detail-panel">
          {selectedRole ? (
            <div className="space-y-5">
              <div className="flex flex-wrap items-start justify-between gap-3 border-b pb-4">
                <div className="min-w-0 space-y-1">
                  <div className="flex flex-wrap items-center gap-2">
                    <h2 className="text-base font-semibold text-foreground">{selectedRole.name}</h2>
                    <BuiltinBadge isBuiltin={selectedRole.isBuiltin} />
                    <ClientBadge role={selectedRole} clientNames={clientNames} />
                  </div>
                  {selectedRole.description && (
                    <p className="text-sm text-muted-foreground">{selectedRole.description}</p>
                  )}
                </div>

                <div className="flex items-center gap-1.5">
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    onClick={() => editDialog.open(selectedRole)}
                    disabled={!canManage}
                    data-testid={`role-edit-button-${selectedRole.id}`}
                  >
                    <Edit className="mr-1.5 h-3.5 w-3.5" />
                    {m['common.edit']()}
                  </Button>
                  {!selectedRole.isBuiltin && (
                    <Button
                      type="button"
                      variant="outline"
                      size="sm"
                      className="text-destructive hover:text-destructive"
                      onClick={() => deleteDialog.open(selectedRole)}
                      disabled={!canManage}
                      data-testid={`role-delete-button-${selectedRole.id}`}
                    >
                      <Trash2 className="mr-1.5 h-3.5 w-3.5" />
                      {m['common.delete']()}
                    </Button>
                  )}
                </div>
              </div>

              <RolePermissionMatrix
                realmId={realmId}
                role={selectedRole}
                canManagePermissions={canManagePermissions}
                canCreatePermissions={canCreatePermissions}
              />
            </div>
          ) : (
            <div className="py-12 text-center text-sm text-muted-foreground">
              {m['roles.select_role_prompt']()}
            </div>
          )}
        </div>
      </div>

      {editDialog.selectedItem && (
        <EditRoleDialog
          open={editDialog.isOpen}
          onOpenChange={editDialog.onOpenChange}
          role={editDialog.selectedItem}
          realmId={editDialog.selectedItem.realmId}
        />
      )}

      {deleteDialog.selectedItem && (
        <DeleteRoleDialog
          open={deleteDialog.isOpen}
          onOpenChange={deleteDialog.onOpenChange}
          role={deleteDialog.selectedItem}
          realmId={deleteDialog.selectedItem.realmId}
        />
      )}
    </>
  )
}
