import { useState } from 'react'
import { CreateResourceDialog, type ResourceFormConfig } from '@/components/shared'
import { ClientAppSelector } from '@/components/shared/client-app-selector'
import { createRoleSchema, type CreateRoleFormData } from '@/lib/schemas/common'
import { createRole } from '@/lib/api-generated'
import { useRealmId } from '@/stores/auth-store'
import { queryKeys } from '@/data/query-options'
import { useClientApps } from '@/data/use-client-names'
import { ADMIN_WEB_CONSOLE_CLIENT_ID } from '@/lib/constants/auth-constants'
import { Label } from '@/components/ui/label'
import { m } from '@/paraglide/messages'

interface CreateRoleDialogProps {
  open: boolean
  onOpenChange: (open: boolean) => void
  realmId?: string // Optional for backward compatibility
}

// 引用必须稳定：CreateResourceDialog 会在 config.defaultValues 引用变化时
// form.reset()，本组件会因 client 列表异步加载/选择而重渲染，内联对象会把
// 已填字段清空。模块级常量保证 reset 只发生在对话框打开时。
const DEFAULT_VALUES: CreateRoleFormData = { name: '', description: '' }

export function CreateRoleDialog({
  open,
  onOpenChange,
  realmId: realmIdProp,
}: CreateRoleDialogProps) {
  const storeRealmId = useRealmId()
  const realmId = realmIdProp ?? storeRealmId

  // permissions.md §7：client_id 仅是管理命名空间。选择器列出 realm 内的
  // Client App（需 clients.view）；加载失败时隐藏选择器，回落控制台命名空间。
  const clientApps = useClientApps(realmId, open)

  // undefined = 未手动选择，默认控制台命名空间。对话框任何关闭路径都经过
  // onOpenChange，在那里重置选择，下次打开即回到默认。
  const [selectedAppId, setSelectedAppId] = useState<string | undefined>(undefined)
  const handleOpenChange = (next: boolean) => {
    if (!next) {
      setSelectedAppId(undefined)
    }
    onOpenChange(next)
  }
  const selectedApp =
    selectedAppId !== undefined
      ? clientApps.find((app) => app.id === selectedAppId)
      : clientApps.find((app) => app.clientId === ADMIN_WEB_CONSOLE_CLIENT_ID)
  const clientId = selectedApp?.clientId ?? ADMIN_WEB_CONSOLE_CLIENT_ID

  const config: ResourceFormConfig<CreateRoleFormData> = {
    schema: createRoleSchema,
    defaultValues: DEFAULT_VALUES,
    mutationFn: (data: CreateRoleFormData) =>
      createRole({
        body: {
          ...data,
          clientId,
        },
      }),
    getSuccessMessage: (response) => {
      const role = (response as { data?: { name?: string } }).data
      return role
        ? m['roles.added_success']({ name: role.name ?? '' })
        : m['roles.added_success_fallback']()
    },
    queryKeysToInvalidate: [queryKeys.roles(realmId)],
    nameFieldLabel: m['roles.name_label'](),
    nameFieldPlaceholder: m['roles.name_placeholder'](),
    nameFieldHelpText: m['roles.name_help'](),
    nameFieldTestId: 'role-create-name-input',
    nameInputId: 'role-name',
    descriptionFieldPlaceholder: m['roles.description_placeholder'](),
    descriptionFieldTestId: 'role-create-description-input',
    descriptionInputId: 'role-description',
    submitButtonTestId: 'role-create-submit-button',
    submitButtonText: m['roles.add_button_short'](),
    submittingButtonText: m['roles.adding'](),
  }

  return (
    <CreateResourceDialog
      open={open}
      onOpenChange={handleOpenChange}
      config={config}
      title={m['roles.add_title']()}
      description={m['roles.add_description']()}
      additionalFields={
        clientApps.length > 0 && (
          <div className="space-y-2">
            <Label>{m['roles.client_app_label']()}</Label>
            <ClientAppSelector
              clientApps={clientApps}
              value={selectedApp?.id}
              onChange={setSelectedAppId}
            />
            <p className="text-xs text-muted-foreground">{m['roles.client_app_help']()}</p>
          </div>
        )
      }
    />
  )
}
