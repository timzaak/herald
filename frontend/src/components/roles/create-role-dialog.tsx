import { useState } from 'react'
import { CreateResourceDialog, type ResourceFormConfig } from '@/components/shared'
import { ClientAppSelector } from '@/components/shared/client-app-selector'
import { createRoleSchema, type CreateRoleFormData } from '@/lib/schemas/common'
import { createRole } from '@/lib/api-generated'
import { useRealmId } from '@/stores/auth-store'
import type { RoleResponse } from '@/lib/api-generated'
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

// 引用必须稳定：CreateResourceDialog 在 defaultValues 引用变化时 form.reset()，
// 内联对象会在异步重渲染时清空已填字段。
const DEFAULT_VALUES: CreateRoleFormData = { name: '', description: '' }

export function CreateRoleDialog({
  open,
  onOpenChange,
  realmId: realmIdProp,
}: CreateRoleDialogProps) {
  const storeRealmId = useRealmId()
  const realmId = realmIdProp ?? storeRealmId

  // permissions.md §7：client_id 仅是管理命名空间；加载失败时回落控制台命名空间。
  const clientApps = useClientApps(realmId, open)

  // undefined = 未手动选择，默认控制台命名空间；关闭时经 onOpenChange 重置。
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

  const config: ResourceFormConfig<CreateRoleFormData, RoleResponse> = {
    schema: createRoleSchema,
    defaultValues: DEFAULT_VALUES,
    mutationFn: async (data: CreateRoleFormData) => {
      const result = await createRole({
        body: {
          ...data,
          clientId,
        },
      })
      if (result.error) throw result.error
      return result.data
    },
    getSuccessMessage: (data) => {
      return m['roles.added_success']({ name: data.name })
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
