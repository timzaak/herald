import { useEffect, useId, useMemo } from 'react'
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
import { createPermissionDefinition } from '@/lib/api-generated'
import type { PermissionResponse } from '@/lib/api-generated'
import { createPermissionSchema, type CreatePermissionFormData } from '@/lib/schemas/common'
import { PermissionFormFields } from './permission-form-fields'
import { useRealmId } from '@/stores/auth-store'
import { queryKeys } from '@/data/query-options'
import { m } from '@/paraglide/messages'

interface CreatePermissionDialogProps {
  open: boolean
  onOpenChange: (open: boolean) => void
  realmId?: string // Optional for backward compatibility
  /** Existing permissions power the resource datalist so new names reuse known
   *  resources instead of spawning typos. Derived inside so the rule has one
   *  owner (both route and role-dialog call sites just pass the list). */
  allPermissions?: PermissionResponse[]
  /** Fires with the created permission, e.g. the role dialog auto-selects it. */
  onPermissionCreated?: (permission: PermissionResponse) => void
}

// 引用必须稳定：useAppForm 在 defaultValues 引用变化时 reset，模块级常量
// 保证 reset 只发生在对话框打开时（同 create-role-dialog 的说明）。
const DEFAULT_VALUES: CreatePermissionFormData = { resource: '', action: '', description: '' }

export function CreatePermissionDialog({
  open,
  onOpenChange,
  realmId: realmIdProp,
  allPermissions = [],
  onPermissionCreated,
}: CreatePermissionDialogProps) {
  const storeRealmId = useRealmId()
  const realmId = realmIdProp ?? storeRealmId
  const datalistId = useId()
  // Unique resources among existing permissions; memoized so parent renders
  // (e.g. checkbox toggles in the role dialog) don't rebuild Set + sort.
  const datalistResources = useMemo(
    () => Array.from(new Set(allPermissions.map((p) => p.resource))).sort(),
    [allPermissions]
  )

  const { isSubmitting, mutate } = useFormMutation({
    mutationFn: async (data: CreatePermissionFormData) => {
      const response = await createPermissionDefinition({
        body: { name: `${data.resource}.${data.action}`, description: data.description },
      })
      if (response.error) throw response.error
      return response.data
    },
    getSuccessMessage: (permission) =>
      permission
        ? m['permissions.added_success']({ name: permission.name })
        : m['permissions.added_success_fallback'](),
    invalidateQueries: [queryKeys.permissions(realmId)],
    onSuccess: (permission) => {
      if (permission) {
        onPermissionCreated?.(permission)
      }
      onOpenChange(false)
    },
  })

  const form = useAppForm({
    schema: createPermissionSchema,
    defaultValues: DEFAULT_VALUES,
    onSubmit: async ({ value }) => {
      await mutate(value)
    },
  })

  // Reset form when dialog opens
  useEffect(() => {
    if (open) {
      form.reset(DEFAULT_VALUES)
    }
  }, [form, open])

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-[425px]">
        <DialogHeader>
          <DialogTitle>{m['permissions.add_title']()}</DialogTitle>
          <DialogDescription>{m['permissions.add_description']()}</DialogDescription>
        </DialogHeader>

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
              idPrefix="permission"
              testIdPrefix="permission-create"
              datalistId={datalistId}
              datalistResources={datalistResources}
              resourcePlaceholder={m['permissions.resource_placeholder']()}
              actionPlaceholder={m['permissions.action_placeholder']()}
              showResourceHelp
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
                disabled={isSubmitting}
                data-testid="permission-create-submit-button"
              >
                {isSubmitting ? m['permissions.adding']() : m['permissions.add_button_short']()}
              </Button>
            </DialogFooter>
          </form>
        </AppForm>
      </DialogContent>
    </Dialog>
  )
}
