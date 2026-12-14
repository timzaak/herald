import { useEffect } from 'react'
import { useAppForm, AppForm } from '@/components/ui/tanstack-form'
import { useFormMutation } from '@/hooks/use-form-mutation'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { Button } from '@/components/ui/button'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { updatePermission } from '@/lib/api-generated'
import type { PermissionResponse } from '@/lib/api-generated'
import { updatePermissionSchema, type UpdatePermissionFormData } from '@/lib/schemas/common'
import { PermissionFormFields } from './permission-form-fields'
import { useRealmId } from '@/stores/auth-store'
import { queryKeys } from '@/data/query-options'
import { AlertCircle } from 'lucide-react'
import { m } from '@/paraglide/messages'

interface EditPermissionDialogProps {
  open: boolean
  onOpenChange: (open: boolean) => void
  permission: PermissionResponse
  realmId?: string // Optional for backward compatibility
}

export function EditPermissionDialog({
  open,
  onOpenChange,
  permission,
  realmId: realmIdProp,
}: EditPermissionDialogProps) {
  const storeRealmId = useRealmId()
  const realmId = realmIdProp ?? storeRealmId
  // permission 来自 dialog manager，是稳定引用；仅在切换目标或重新打开时 reset。
  const currentValues: UpdatePermissionFormData = {
    resource: permission.resource,
    action: permission.action,
    description: permission.description ?? '',
  }

  const { isSubmitting, mutate } = useFormMutation({
    mutationFn: async (data: UpdatePermissionFormData) => {
      const response = await updatePermission({
        path: { permissionDefinitionId: permission.id },
        body: { name: `${data.resource}.${data.action}`, description: data.description },
      })
      if (response.error) throw response.error
      return response.data
    },
    getSuccessMessage: (updated) =>
      updated
        ? m['permissions.updated_success']({ name: updated.name })
        : m['permissions.updated_success_fallback'](),
    invalidateQueries: [queryKeys.permissions(realmId)],
    onSuccess: () => {
      onOpenChange(false)
    },
  })

  const form = useAppForm({
    schema: updatePermissionSchema,
    defaultValues: currentValues,
    onSubmit: async ({ value }) => {
      await mutate(value)
    },
  })

  // Update form values when the edited permission changes
  useEffect(() => {
    if (open) {
      form.reset(currentValues)
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps -- currentValues 由 permission 派生，reset 只应发生在打开或切换目标时
  }, [open, permission, form])

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-[425px]">
        <DialogHeader>
          <DialogTitle>{m['permissions.edit_title']()}</DialogTitle>
          <DialogDescription>{m['permissions.edit_description']()}</DialogDescription>
        </DialogHeader>

        {permission.isBuiltin && (
          <Alert variant="destructive">
            <AlertCircle className="h-4 w-4" />
            <AlertDescription>{m['permissions.builtin_alert']()}</AlertDescription>
          </Alert>
        )}

        <AppForm>
          <form
            onSubmit={(e) => {
              e.preventDefault()
              e.stopPropagation()
              form.handleSubmit()
            }}
            className="space-y-4"
          >
            <PermissionFormFields
              form={form}
              idPrefix="edit-permission"
              testIdPrefix="permission-edit"
              nameDisabled={permission.isBuiltin}
              descriptionDisabled={permission.isBuiltin}
              resourcePlaceholder={permission.resource}
              actionPlaceholder={permission.action}
            />

            <DialogFooter>
              <Button
                type="button"
                variant="outline"
                onClick={() => onOpenChange(false)}
                disabled={isSubmitting}
              >
                {m['common.cancel']()}
              </Button>
              <Button
                type="submit"
                disabled={isSubmitting || permission.isBuiltin}
                data-testid="permission-edit-submit-button"
              >
                {isSubmitting ? m['permissions.updating']() : m['permissions.update_button']()}
              </Button>
            </DialogFooter>
          </form>
        </AppForm>
      </DialogContent>
    </Dialog>
  )
}
