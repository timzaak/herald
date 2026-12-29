import { useMemo, useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { toast } from 'sonner'
import { Button } from '@/components/ui/button'
import { m } from '@/paraglide/messages'
import { setMyAttributes, type UserAttributeEntryDto } from '@/lib/api-generated'
import { myUserAttributesQueryOptions, queryKeys } from '@/data/query-options'
import { resolveApiError } from '@/lib/error-utils'
import { AttributeValuesEditor } from '@/components/shared/attribute-values-editor'
import { useAttributeValues } from '@/components/users/use-attribute-values'
import {
  buildAttributesRecordSchema,
  buildChangedValuesPayload,
  issuesToFieldErrors,
  toWirePayload,
  mapAttributeValidationErrors,
  type AttributeValuesMap,
} from '@/lib/schemas/user-attributes'

// Server-driven (US-UA-005): payload omits untouched keys; an explicit clear submits null.
export function SelfServiceAttributesForm() {
  const { data: entries } = useQuery(myUserAttributesQueryOptions)

  if (!entries || entries.length === 0) {
    // Empty response renders nothing: non-self-editable attributes never appear user-facing.
    return null
  }

  const stateKey = entries.map((entry) => entry.name + ':' + entry.values.join(',')).join('|')

  return <SelfServiceAttributesFormInner key={stateKey} entries={entries} />
}

function SelfServiceAttributesFormInner({ entries }: { entries: UserAttributeEntryDto[] }) {
  const queryClient = useQueryClient()
  const initial = useMemo<AttributeValuesMap>(
    () => Object.fromEntries(entries.map((entry) => [entry.name, [...entry.values]])),
    [entries]
  )
  const { values, setValues, errors, setErrors, handleChange } = useAttributeValues(initial)
  const [saveError, setSaveError] = useState<string | null>(null)

  const mutation = useMutation({
    mutationFn: async (payload: Record<string, string | string[] | null>) => {
      const response = await setMyAttributes({ body: { attributes: payload } })
      if (response.error) throw response.error
      return response.data
    },
    onSuccess: (data) => {
      void queryClient.invalidateQueries({ queryKey: queryKeys.myUserAttributes() })
      setErrors(Object.create(null))
      setSaveError(null)
      toast.success(m['user_attributes.self_saved']())
      // Re-seed directly from the response too (a cached refetch may return identical data).
      setValues(Object.fromEntries(data.attributes.map((entry) => [entry.name, [...entry.values]])))
    },
    onError: (mutationError) => {
      const resolved = resolveApiError(mutationError)
      if (resolved.code === 'attribute_validation_failed') {
        // Field-level messages from details.errors; inputs stay editable (all-or-nothing persistence).
        setErrors(mapAttributeValidationErrors(resolved.details))
        setSaveError(null)
        return
      }
      setErrors(Object.create(null))
      setSaveError(resolved.message ?? m['user_attributes.self_save_failed']())
    },
  })

  // One diff scan per render, shared by the save button and the submit handler.
  const payload = useMemo(() => buildChangedValuesPayload(initial, values), [initial, values])
  const hasChanges = payload !== null

  const handleSubmit = () => {
    if (payload === null) {
      setSaveError(null)
      return
    }
    // Client mirrors first for instant feedback; the server stays authoritative (its 400s land on the same fields).
    const schema = buildAttributesRecordSchema(entries)
    const parsed = schema.safeParse(payload)
    if (!parsed.success) {
      setErrors(issuesToFieldErrors(parsed.error))
      return
    }
    setErrors(Object.create(null))
    void mutation.mutate(toWirePayload(payload, entries))
  }

  return (
    <section className="space-y-4" data-testid="self-service-attributes-section">
      <h2 className="text-base font-semibold">{m['user_attributes.self_section_title']()}</h2>
      {/* Editor directly, no UserAttributesSection chrome: the admin label
          duplicates this h2; the save-order hint is admin jargon on a
          user-facing profile. */}
      <AttributeValuesEditor
        entries={entries}
        values={values}
        onChange={handleChange}
        errors={errors}
        testidPrefix="my-attribute-"
      />
      {saveError && (
        <p className="text-sm text-destructive" data-testid="self-service-attributes-error">
          {saveError}
        </p>
      )}
      <Button
        onClick={handleSubmit}
        disabled={!hasChanges}
        loading={mutation.isPending}
        data-testid="self-service-attributes-save-button"
      >
        {mutation.isPending ? m['user_attributes.saving']() : m['common.save']()}
      </Button>
    </section>
  )
}
