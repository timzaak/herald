import { useEffect, useState } from 'react'
import { useMutation, useQueryClient } from '@tanstack/react-query'
import { toast } from 'sonner'
import { useAppForm, AppForm } from '@/components/ui/tanstack-form'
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
import { TextField, TextareaField, SwitchField } from '@/components/shared/form-fields'
import { m } from '@/paraglide/messages'
import {
  createUserAttributeDefinition,
  updateUserAttributeDefinition,
  type UserAttributeDefinitionDto,
} from '@/lib/api-generated'
import {
  attributeDefinitionSchema,
  parseEnumOptions,
  parseMaxLength,
  type AttributeDefinitionFormValues,
} from '@/lib/schemas/user-attributes'
import { resolveApiError } from '@/lib/error-utils'
import { invalidateUserAttributeCaches } from '@/data/query-options'

/**
 * Create / edit attribute definition dialog (user-attributes, US-UA-001).
 * One component, two modes: edit keeps the name read-only — the name is the
 * identity of stored values and immutable (rename = delete + re-declare).
 * A 409 attribute_conflict renders the conflicting-user count and the
 * server's samples (up to 5) INSIDE the dialog so the admin can decide:
 * cancel, widen the rules, or fix the stored values first.
 */

interface ConflictInfo {
  attribute: string
  conflictingUsers: number
  samples: Array<{ userId: string; values: string[] }>
}

interface AttributeDefinitionDialogProps {
  open: boolean
  onOpenChange: (open: boolean) => void
  realmId: string
  mode: 'create' | 'edit'
  definition?: UserAttributeDefinitionDto
  onSuccess: () => void
}

function emptyValues(): AttributeDefinitionFormValues {
  return {
    name: '',
    displayName: '',
    valueType: 'string',
    required: false,
    maxLength: '',
    enumOptions: '',
    regex: '',
    multiValue: false,
    selfEditable: false,
    thirdPartyVisible: false,
  }
}

function valuesFromDefinition(
  definition: UserAttributeDefinitionDto
): AttributeDefinitionFormValues {
  return {
    name: definition.name,
    displayName: definition.displayName,
    valueType: (definition.valueType as AttributeDefinitionFormValues['valueType']) ?? 'string',
    required: definition.required,
    maxLength: definition.maxLength != null ? String(definition.maxLength) : '',
    enumOptions: (definition.enumOptions ?? []).join('\n'),
    regex: definition.regex ?? '',
    multiValue: definition.multiValue,
    selfEditable: definition.selfEditable,
    thirdPartyVisible: definition.thirdPartyVisible,
  }
}

function toRequestBody(values: AttributeDefinitionFormValues) {
  return {
    displayName: values.displayName,
    valueType: values.valueType,
    required: values.required,
    maxLength: parseMaxLength(values.maxLength),
    enumOptions: parseEnumOptions(values.enumOptions),
    regex: values.regex.length > 0 ? values.regex : null,
    multiValue: values.multiValue,
    selfEditable: values.selfEditable,
    thirdPartyVisible: values.thirdPartyVisible,
  }
}

function extractConflict(details: unknown): ConflictInfo | null {
  if (details == null || typeof details !== 'object') return null
  const record = details as Record<string, unknown>
  if (typeof record.attribute !== 'string') return null
  const conflictingUsers = typeof record.conflictingUsers === 'number' ? record.conflictingUsers : 0
  const rawSamples = Array.isArray(record.samples) ? record.samples : []
  const samples = rawSamples
    .map((sample) => {
      if (sample == null || typeof sample !== 'object') return null
      const candidate = sample as Record<string, unknown>
      if (typeof candidate.userId !== 'string' || !Array.isArray(candidate.values)) return null
      return {
        userId: candidate.userId,
        values: candidate.values.filter((value): value is string => typeof value === 'string'),
      }
    })
    .filter((sample): sample is { userId: string; values: string[] } => sample !== null)
  return { attribute: record.attribute, conflictingUsers, samples }
}

export function AttributeDefinitionDialog({
  open,
  onOpenChange,
  realmId,
  mode,
  definition,
  onSuccess,
}: AttributeDefinitionDialogProps) {
  const queryClient = useQueryClient()
  const [errorMessage, setErrorMessage] = useState<string | null>(null)
  const [conflict, setConflict] = useState<ConflictInfo | null>(null)
  const isEdit = mode === 'edit'

  const mutation = useMutation({
    mutationFn: async (values: AttributeDefinitionFormValues) => {
      if (isEdit && definition) {
        const response = await updateUserAttributeDefinition({
          path: { attributeName: definition.name },
          body: toRequestBody(values),
        })
        if (response.error) throw response.error
        return response.data
      }
      const response = await createUserAttributeDefinition({
        body: { ...toRequestBody(values), name: values.name },
      })
      if (response.error) throw response.error
      return response.data
    },
    onSuccess: () => {
      // Value faces embed definition fields — a created/reshaped definition
      // must appear in the per-user value caches without waiting out the
      // staleTime window.
      invalidateUserAttributeCaches(queryClient, realmId)
      toast.success(
        isEdit
          ? m['user_attributes.definition_updated']()
          : m['user_attributes.definition_created']()
      )
      setErrorMessage(null)
      setConflict(null)
      onSuccess()
    },
    onError: (error) => {
      const resolved = resolveApiError(error)
      // 409 conflict keeps the dialog open with the count + samples; every
      // other failure shows the server's authoritative message.
      if (resolved.code === 'attribute_conflict') {
        setConflict(extractConflict(resolved.details))
        setErrorMessage(resolved.message ?? m['user_attributes.definition_save_failed']())
      } else {
        setConflict(null)
        setErrorMessage(resolved.message ?? m['user_attributes.definition_save_failed']())
      }
    },
  })

  // One schema for both modes: the edit form keeps the name value
  // (read-only input, never submitted — the request takes the name from
  // the path), so the form value shape stays a single type.
  const form = useAppForm({
    schema: attributeDefinitionSchema,
    defaultValues: isEdit && definition ? valuesFromDefinition(definition) : emptyValues(),
    onSubmit: async ({ value }) => {
      setErrorMessage(null)
      setConflict(null)
      // The mutation's onError renders the message/conflict in-dialog;
      // swallow the rethrow so the form does not surface an unhandled
      // rejection on top of the field-level feedback.
      await mutation.mutateAsync(value).catch(() => undefined)
    },
  })

  useEffect(() => {
    if (open) {
      form.reset(isEdit && definition ? valuesFromDefinition(definition) : emptyValues())
      setErrorMessage(null)
      setConflict(null)
    }
    // reset is stable; mode/definition identity changes re-seed via the key
    // the parent attaches.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, definition])

  const isSubmitting = mutation.isPending

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-lg" data-testid="attribute-definition-dialog">
        <DialogHeader>
          <DialogTitle data-testid="attribute-definition-dialog-title">
            {isEdit ? m['user_attributes.edit_title']() : m['user_attributes.create_title']()}
          </DialogTitle>
          <DialogDescription>{m['user_attributes.dialog_description']()}</DialogDescription>
        </DialogHeader>

        <AppForm>
          <form
            onSubmit={(event) => {
              event.preventDefault()
              event.stopPropagation()
              form.handleSubmit()
            }}
            className="space-y-4"
          >
            <TextField
              form={form}
              name="name"
              label={m['user_attributes.field_name']()}
              inputId="attribute-name"
              placeholder="plan"
              dataTestId="attribute-name-input"
              disabled={isEdit}
              helpText={isEdit ? m['user_attributes.name_immutable']() : undefined}
            />

            <TextField
              form={form}
              name="displayName"
              label={m['user_attributes.field_display_name']()}
              inputId="attribute-display-name"
              dataTestId="attribute-display-name-input"
            />

            <form.Field
              name="valueType"
              children={(field) => (
                <div className="space-y-2">
                  <Label htmlFor="attribute-value-type">
                    {m['user_attributes.field_value_type']()}
                  </Label>
                  <Select
                    value={field.state.value}
                    onValueChange={(value) =>
                      field.handleChange(value as AttributeDefinitionFormValues['valueType'])
                    }
                    data-testid="attribute-value-type-select"
                  >
                    <SelectTrigger id="attribute-value-type">
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      <SelectItem value="string">
                        {m['user_attributes.value_type_string']()}
                      </SelectItem>
                      <SelectItem value="integer">
                        {m['user_attributes.value_type_integer']()}
                      </SelectItem>
                      <SelectItem value="decimal">
                        {m['user_attributes.value_type_decimal']()}
                      </SelectItem>
                    </SelectContent>
                  </Select>
                </div>
              )}
            />

            <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
              <TextField
                form={form}
                name="maxLength"
                label={m['user_attributes.field_max_length']()}
                inputId="attribute-max-length"
                inputMode="numeric"
                placeholder="256"
                dataTestId="attribute-max-length-input"
              />

              <TextField
                form={form}
                name="regex"
                label={m['user_attributes.field_regex']()}
                inputId="attribute-regex"
                placeholder="^[a-z]+$"
                dataTestId="attribute-regex-input"
              />
            </div>

            <TextareaField
              form={form}
              name="enumOptions"
              label={m['user_attributes.field_enum_options']()}
              inputId="attribute-enum-options"
              placeholder={'free\npro\nenterprise'}
              rows={3}
              helpText={m['user_attributes.enum_options_hint']()}
              dataTestId="attribute-enum-options-input"
            />

            <div className="space-y-3 rounded-md border border-border p-4">
              <SwitchField
                form={form}
                name="required"
                label={m['user_attributes.field_required']()}
                description={m['user_attributes.hint_required']()}
                inputId="attribute-required-switch"
                dataTestId="attribute-required-switch"
              />
              <SwitchField
                form={form}
                name="multiValue"
                label={m['user_attributes.field_multi_value']()}
                description={m['user_attributes.hint_multi_value']()}
                inputId="attribute-multi-value-switch"
                dataTestId="attribute-multi-value-switch"
              />
              <SwitchField
                form={form}
                name="selfEditable"
                label={m['user_attributes.field_self_editable']()}
                description={m['user_attributes.hint_self_editable']()}
                inputId="attribute-self-editable-switch"
                dataTestId="attribute-self-editable-switch"
              />
              <SwitchField
                form={form}
                name="thirdPartyVisible"
                label={m['user_attributes.field_third_party_visible']()}
                description={m['user_attributes.hint_third_party_visible']()}
                inputId="attribute-third-party-visible-switch"
                dataTestId="attribute-third-party-visible-switch"
              />
            </div>

            {errorMessage && (
              <div className="space-y-2 rounded-md border border-destructive/50 bg-destructive/10 p-3">
                <p className="text-sm text-destructive" data-testid="attribute-definition-error">
                  {errorMessage}
                </p>
                {conflict && (
                  <div className="space-y-1" data-testid="attribute-conflict-samples">
                    <p className="text-sm text-destructive" data-testid="attribute-conflict-count">
                      {m['user_attributes.conflict_count']({
                        count: conflict.conflictingUsers,
                        attribute: conflict.attribute,
                      })}
                    </p>
                    <ul className="space-y-1 text-xs text-muted-foreground">
                      {conflict.samples.map((sample) => (
                        <li key={sample.userId}>
                          {sample.userId}: {sample.values.join(', ')}
                        </li>
                      ))}
                    </ul>
                    <p className="text-xs text-muted-foreground">
                      {m['user_attributes.conflict_hint']()}
                    </p>
                  </div>
                )}
              </div>
            )}

            <DialogFooter>
              <Button
                type="button"
                onClick={() => onOpenChange(false)}
                variant="outline"
                data-testid="attribute-definition-cancel-button"
              >
                {m['common.cancel']()}
              </Button>
              <Button
                type="submit"
                disabled={isSubmitting}
                data-testid="attribute-definition-submit-button"
              >
                {isSubmitting
                  ? m['user_attributes.saving']()
                  : isEdit
                    ? m['user_attributes.save_changes']()
                    : m['user_attributes.create']()}
              </Button>
            </DialogFooter>
          </form>
        </AppForm>
      </DialogContent>
    </Dialog>
  )
}
