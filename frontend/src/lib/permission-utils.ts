import type { PermissionResponse } from '@/lib/api-generated'
import { m } from '@/paraglide/messages'

// 与角色权限穿梭框一致的分组轴：resource 是权限唯一的分类维度
// （permissions.md），名称中的资源前缀在这里作为分组表头展示。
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

// 计数文案与角色权限穿梭框共用同一消息键（两种语言文本完全相同），
// 避免同一句式维护两套键后各自漂移。
export function permissionCountText(count: number): string {
  return count === 1
    ? m['roles.permission_count']({ count })
    : m['roles.permission_count_plural']({ count })
}
