import type { PermissionResponse } from '@/lib/api-generated'

// resource 是权限唯一的分类维度（permissions.md），
// 名称中的资源前缀在这里作为分组表头展示。
export function groupPermissionsByResource(
  permissions: PermissionResponse[]
): Map<string, PermissionResponse[]> {
  const grouped = new Map<string, PermissionResponse[]>()
  permissions.forEach((permission) => {
    const resource = permission.resource
    if (!grouped.has(resource)) {
      grouped.set(resource, [])
    }
    grouped.get(resource)!.push(permission)
  })
  return grouped
}

// 权限目录的两种视图（permissions 表格与角色权限矩阵）共用的搜索匹配：
// 名称/资源/操作/描述不区分大小写包含即命中。
export function permissionMatchesSearch(permission: PermissionResponse, search: string): boolean {
  const query = search.trim().toLowerCase()
  if (!query) return true
  return (
    permission.name.toLowerCase().includes(query) ||
    permission.resource.toLowerCase().includes(query) ||
    permission.action.toLowerCase().includes(query) ||
    (permission.description?.toLowerCase().includes(query) ?? false)
  )
}
