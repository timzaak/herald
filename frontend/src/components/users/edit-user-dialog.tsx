import { useEffect, useMemo, useRef, useState } from 'react'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { toast } from 'sonner'
import { useAppForm, AppForm } from '@/components/ui/tanstack-form'
import { updateUserSchema, type UpdateUserFormData } from '@/lib/schemas/common'
import { updateUser, setUserAttributes, updateUserRoles } from '@/lib/api-generated'
import { useFormMutation } from '@/hooks/use-form-mutation'
import { RoleSelector } from '@/components/shared/role-selector'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { Button } from '@/components/ui/button'
import { Label } from '@/components/ui/label'
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui/select'
import { getFieldErrorMessage } from '@/lib/form-utils'
import { getWritableUserStatusOptions } from '@/lib/constants/user'
import { useRealmId } from '@/stores/auth-store'
import type { UserResponse } from '@/lib/api-generated'
import {
  adminRolesQueryOptions,
  adminUserRolesQueryOptions,
  queryKeys,
  userAttributesQueryOptions,
} from '@/data/query-options'
import { useClientNames } from '@/data/use-client-names'
import { TextField } from '@/components/shared/form-fields'
import { m } from '@/paraglide/messages'
import { UserAttributesSection } from './user-attributes-section'
import { useAttributeValues } from './use-attribute-values'
import {
  buildAttributesRecordSchema,
  buildChangedValuesPayload,
  issuesToFieldErrors,
  mapAttributeValidationErrors,
  toWirePayload,
  valuesChanged,
  type AttributeValuesMap,
} from '@/lib/schemas/user-attributes'
import { resolveApiError, getErrorMessage } from '@/lib/error-utils'

interface EditUserDialogProps {
  open: boolean
  onOpenChange: (open: boolean) => void
  realmId?: string // Optional for backward compatibility
  user: UserResponse
  /** users.manage gate: without it the attribute region renders read-only
   * and no attribute write request is ever issued (PRD §7 — the region is
   * visible to users.view holders, writable only with users.manage). */
  canManage?: boolean
}

export function EditUserDialog({
  open,
  onOpenChange,
  realmId: realmIdProp,
  user,
  canManage = true,
}: EditUserDialogProps) {
  const storeRealmId = useRealmId()
  const realmId = realmIdProp ?? storeRealmId
  const queryClient = useQueryClient()

  // The attribute region's ONLY data source: the value endpoint embeds the
  // rendering fields, so the dialog never calls the settings.view-gated
  // definition list (delegated admins with users.manage but no
  // settings.view still get the region).
  const { data: attributeEntries } = useQuery(userAttributesQueryOptions(realmId, user.id, open))

  const {
    values: attributeValues,
    setValues: setAttributeValues,
    errors: fieldErrors,
    setErrors: setFieldErrors,
    handleChange: handleAttributeChange,
  } = useAttributeValues(Object.create(null))
  const [attributeInitial, setAttributeInitial] = useState<AttributeValuesMap>(Object.create(null))
  const [partialSave, setPartialSave] = useState<{
    attributesPersisted: boolean
    reason: string
  } | null>(null)
  const [attributeBanner, setAttributeBanner] = useState<string | null>(null)
  const [savingAttributes, setSavingAttributes] = useState(false)

  // Roles region. Assignment saves IMMEDIATELY (PUT replace-all) on every
  // change, independent of the form's submit; without users.manage the
  // selector renders read-only and no role write is ever issued (same
  // contract as the attribute region).
  const { data: rolesData, isLoading: isLoadingRoles } = useQuery(adminRolesQueryOptions(realmId))
  const clientNames = useClientNames(realmId, open)
  const {
    data: userRolesResponse,
    isLoading: isLoadingUserRoles,
    isFetching: isFetchingUserRoles,
  } = useQuery({
    ...adminUserRolesQueryOptions(realmId, user.id),
    enabled: open && !!realmId && !!user.id,
  })
  const derivedRoleIds = useMemo(
    () => userRolesResponse?.data?.roles?.map((role) => role.id) ?? [],
    [userRolesResponse]
  )
  const [selectedRoleIds, setSelectedRoleIds] = useState<string[]>([])
  const [isSavingRoles, setIsSavingRoles] = useState(false)

  // Sync server roles into the selector when the dialog opens or the query
  // refetches. Comparison is set-based: get_user_roles has no ORDER BY, so a
  // reordered echo is not a change. While a refetch is in flight the local
  // selection leads — adopting the (possibly stale) cache mid-flight is what
  // bounced the selector through an old snapshot right after a successful save.
  useEffect(() => {
    const sameSelection =
      selectedRoleIds.length === derivedRoleIds.length &&
      selectedRoleIds.every((roleId) => derivedRoleIds.includes(roleId))
    if (!open || isFetchingUserRoles || derivedRoleIds.length === 0) return
    if (!sameSelection) {
      setSelectedRoleIds(derivedRoleIds)
    }
  }, [open, isFetchingUserRoles, derivedRoleIds, selectedRoleIds])

  const handleRoleChange = async (newRoleIds: string[]) => {
    if (isSavingRoles) return
    setIsSavingRoles(true)
    try {
      // The generated client resolves non-2xx responses instead of throwing
      // ({ data, error }) — rethrow so the toast below actually runs instead
      // of silently rolling the selector back to the unsaved state.
      const response = await updateUserRoles({
        path: { userId: user.id },
        body: { roleIds: newRoleIds },
      })
      if (response.error) throw response.error
      setSelectedRoleIds(newRoleIds)
      void queryClient.invalidateQueries({
        queryKey: queryKeys.adminUserRoles(realmId, user.id),
      })
      void queryClient.invalidateQueries({ queryKey: queryKeys.usersList(realmId) })
    } catch (error) {
      toast.error(getErrorMessage(error) ?? m['users.manage_roles_save_failed']())
    } finally {
      setIsSavingRoles(false)
    }
  }

  // Seed the editable attribute state when the dialog opens (fresh server
  // echo). Later refetches while open — the post-save echo, or a concurrent
  // change by another admin — adopt the server state for untouched keys but
  // KEEP locally dirty keys: an unconditional reset silently dropped edits
  // typed while the save round-trip was in flight (and cleared the
  // partial-save banner with them).
  const wasOpenRef = useRef(false)
  const attributeInitialRef = useRef<AttributeValuesMap>(Object.create(null))
  useEffect(() => {
    if (!open) {
      wasOpenRef.current = false
      setFieldErrors(Object.create(null))
      setPartialSave(null)
      setAttributeBanner(null)
      return
    }
    if (!attributeEntries) return
    const seed: AttributeValuesMap = Object.fromEntries(
      attributeEntries.map((entry) => [entry.name, [...entry.values]])
    )
    if (!wasOpenRef.current) {
      wasOpenRef.current = true
      attributeInitialRef.current = seed
      setAttributeValues(seed)
      setAttributeInitial(seed)
      setFieldErrors(Object.create(null))
      setPartialSave(null)
      setAttributeBanner(null)
      return
    }
    const prevInitial = attributeInitialRef.current
    attributeInitialRef.current = seed
    setAttributeInitial(seed)
    setAttributeValues((current) => {
      // Null prototype — attribute names are server data ("__proto__" is a
      // legal name); a plain literal would drop that key on assignment.
      const merged = Object.create(null) as AttributeValuesMap
      Object.assign(merged, seed)
      for (const [name, values] of Object.entries(current)) {
        const before = prevInitial[name] ?? []
        if (valuesChanged(before, values) && Object.hasOwn(seed, name)) merged[name] = values
      }
      return merged
    })
  }, [open, attributeEntries, setAttributeValues, setFieldErrors])

  const { isSubmitting, mutate } = useFormMutation({
    // The generated client resolves non-2xx responses instead of throwing
    // ({ data, error }); rethrow so the error paths (toast + the
    // partial-success banner below) can actually run.
    mutationFn: (data: UpdateUserFormData) =>
      updateUser({
        path: { userId: user.id },
        body: data,
      }).then((response) => {
        if (response.error) throw response.error
        return response.data
      }),
    getSuccessMessage: () => m['users.user_updated']({ email: user.email }),
    invalidateQueries: [queryKeys.usersList(realmId)],
    onSuccess: () => {
      onOpenChange(false)
    },
  })

  const form = useAppForm({
    schema: updateUserSchema,
    defaultValues: {
      email: user.email,
      nickname: user.nickname ?? '',
      status: user.status === 'normal' || user.status === 'forbidden' ? user.status : undefined,
    },
    onSubmit: async ({ value }) => {
      setPartialSave(null)
      setAttributeBanner(null)

      // 1. Attribute step (merge write of the CHANGED keys only). A
      //    rejection aborts the whole save — the base-profile update is
      //    never issued, so a validation failure leaves zero writes
      //    behind (save-order invariant).
      let attributesPersisted = false
      if (canManage && attributeEntries && attributeEntries.length > 0) {
        const payload = buildChangedValuesPayload(attributeInitial, attributeValues)
        if (payload !== null) {
          const schema = buildAttributesRecordSchema(attributeEntries)
          const parsed = schema.safeParse(payload)
          if (!parsed.success) {
            setFieldErrors(issuesToFieldErrors(parsed.error))
            return
          }
          const wire = toWirePayload(payload, attributeEntries)
          setSavingAttributes(true)
          let attributeFailed = false
          try {
            const response = await setUserAttributes({
              path: { userId: user.id },
              body: { attributes: wire },
            })
            if (response.error) {
              attributeFailed = true
              const resolved = resolveApiError(response.error)
              if (resolved.code === 'attribute_validation_failed') {
                setFieldErrors(mapAttributeValidationErrors(resolved.details))
              } else {
                // attribute_undeclared (concurrent definition change) or a
                // transport failure: banner with the server's guidance.
                setAttributeBanner(resolved.message ?? getErrorMessage(response.error))
              }
            } else {
              attributesPersisted = true
              setFieldErrors(Object.create(null))
              void queryClient.invalidateQueries({
                queryKey: queryKeys.userAttributes(realmId, user.id),
              })
            }
          } catch (transportError) {
            attributeFailed = true
            setAttributeBanner(getErrorMessage(transportError))
          } finally {
            setSavingAttributes(false)
          }
          if (attributeFailed) return
        }
      }

      // 2. Base profile step. Failure here is the partial-success state:
      //    attributes persisted, base info not — the dialog stays open
      //    with a banner; re-submitting re-runs both (idempotent merge).
      //    When no attribute write happened (nothing changed, no
      //    self-manage gate, or entries still loading) nothing was
      //    persisted, so the "attributes were saved" claim would lie —
      //    the banner states the plain base-profile failure instead.
      try {
        await mutate(value)
      } catch (baseError) {
        setPartialSave({
          attributesPersisted,
          reason: getErrorMessage(baseError),
        })
      }
    },
  })

  // Reset form when user data changes or dialog opens
  useEffect(() => {
    if (open) {
      form.reset({
        email: user.email,
        nickname: user.nickname ?? '',
        status: user.status === 'normal' || user.status === 'forbidden' ? user.status : undefined,
      })
    }
  }, [form, open, user])

  const showAttributeSection = attributeEntries !== undefined && attributeEntries.length > 0
  const isSubmittingAnything = isSubmitting || savingAttributes || isSavingRoles

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-lg" data-testid="user-edit-dialog">
        <DialogHeader>
          <DialogTitle data-testid="user-edit-dialog-title">{m['users.edit_title']()}</DialogTitle>
          <DialogDescription>{m['users.edit_description']()}</DialogDescription>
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
            <TextField
              form={form}
              name="email"
              label={m['users.form_email']()}
              inputId="email"
              type="email"
              dataTestId="user-edit-email-input"
              disabled
              helpText={m['users.form_email_readonly']()}
            />

            <TextField
              form={form}
              name="nickname"
              label={m['users.form_nickname']()}
              inputId="nickname"
              dataTestId="user-edit-nickname-input"
            />

            <form.Field
              name="status"
              children={(field) => (
                <div className="space-y-2">
                  <Label htmlFor="status">{m['users.form_status']()}</Label>
                  <Select
                    value={String(field.state.value ?? '')}
                    onValueChange={(value) => field.handleChange(value as 'normal' | 'forbidden')}
                    data-testid="user-edit-status-select"
                  >
                    <SelectTrigger>
                      <SelectValue placeholder={m['users.form_select_status']()} />
                    </SelectTrigger>
                    <SelectContent>
                      {getWritableUserStatusOptions().map((option) => (
                        <SelectItem key={option.value} value={option.value}>
                          {option.label}
                        </SelectItem>
                      ))}
                    </SelectContent>
                  </Select>
                  {(field.state.meta.isTouched || form.state.isSubmitted) &&
                    field.state.meta.errors.length > 0 && (
                      <p className="text-sm text-destructive">
                        {getFieldErrorMessage(field.state.meta)}
                      </p>
                    )}
                </div>
              )}
            />

            <div className="space-y-2">
              <label className="block text-sm font-medium" data-testid="user-edit-roles-label">
                {m['users.manage_roles_assign_label']()}
              </label>
              <RoleSelector
                roles={rolesData ?? []}
                selectedRoleIds={selectedRoleIds}
                onChange={handleRoleChange}
                disabled={isSavingRoles || !canManage || isLoadingRoles || isLoadingUserRoles}
                placeholder={
                  isLoadingRoles || isLoadingUserRoles
                    ? m['users.manage_roles_loading']()
                    : m['users.manage_roles_select_placeholder']()
                }
                clientNames={clientNames}
              />
              <p className="text-xs text-muted-foreground">{m['users.manage_roles_help']()}</p>
            </div>

            {showAttributeSection && (
              <UserAttributesSection
                entries={attributeEntries}
                values={attributeValues}
                onChange={handleAttributeChange}
                errors={fieldErrors}
                disabled={!canManage}
              />
            )}

            {attributeBanner && (
              <p className="text-sm text-destructive" data-testid="user-attribute-banner">
                {attributeBanner}
              </p>
            )}

            {partialSave && (
              <p className="text-sm text-destructive" data-testid="user-edit-partial-save-error">
                {partialSave.attributesPersisted
                  ? m['users.partial_save_error']({ reason: partialSave.reason })
                  : m['users.base_save_error']({ reason: partialSave.reason })}
              </p>
            )}

            <DialogFooter>
              <Button
                type="button"
                onClick={() => onOpenChange(false)}
                variant="outline"
                data-testid="user-edit-cancel-button"
              >
                {m['common.cancel']()}
              </Button>
              <Button
                type="submit"
                disabled={isSubmittingAnything}
                data-testid="user-edit-submit-button"
              >
                {isSubmittingAnything ? m['users.form_editing']() : m['users.edit_title']()}
              </Button>
            </DialogFooter>
          </form>
        </AppForm>
      </DialogContent>
    </Dialog>
  )
}
