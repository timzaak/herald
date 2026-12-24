import { useAuth } from '@/hooks/use-auth'
import { hasAdminPermission } from '@/lib/constants/auth-constants'

/** Unified permission + role checks (merges use-permission and use-auth-check). */
export function usePermission() {
  const { permissions, roles, isLoading } = useAuth()

  const safePermissions = (permissions || []).map((permission) => permission.replace(':', '.'))
  const safeRoles = roles || []

  return {
    hasPermission: (permission: string) => safePermissions.includes(permission),
    hasAnyPermission: (permissionList: string[]) =>
      permissionList.some((p) => safePermissions.includes(p)),
    hasAllPermissions: (permissionList: string[]) =>
      permissionList.every((p) => safePermissions.includes(p)),

    hasRole: (role: string) => safeRoles.includes(role),
    hasAnyRole: (roleList: string[]) => roleList.some((r) => safeRoles.includes(r)),

    hasAdminPermission: hasAdminPermission(safePermissions),

    permissions: safePermissions,
    roles: safeRoles,
    isLoading,
  }
}
