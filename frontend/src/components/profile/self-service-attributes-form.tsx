import { useMemo, useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { toast } from 'sonner'
import { Button } from '@/components/ui/button'
import { m } from '@/paraglide/messages'
import { setMyAttributes, type UserAttributeEntryDto } from '@/lib/api-generated'
import { myUserAttributesQueryOptions, queryKeys } from '@/data/query-options'
import { resolveApiError } from '@/lib/error-utils'
import { UserAttributesSection } from '@/components/users/user-attributes-section'
import { useAttributeValues } from '@/components/users/use-attribute-values'
import {
  buildAttributesRecordSchema,
  buildChangedValuesPayload,
  issuesToFieldErrors,
  toWirePayload,
  mapAttributeValidationErrors,
  type AttributeValuesMap,
} from '@/lib/schemas/user-attributes'

/**
 * Self-service attributes form for the profile page (user-attributes,
 * US-UA-005). Fully server-driven: only the attributes the server returns
 * (selfEditable ones) render — the component never holds a full list to
 * filter locally. An empty response renders nothing at all: a realm
 * without self-service attributes keeps a pixel-identical profile page.
 * Payload follows the change-key rule: untouched keys are omitted (an
 * untouched, never-set required attribute cannot block the save), an
 * explicit clear submits null.
 *
 * The inner form is keyed on the server state (NicknameEditForm pattern):
 * a refetch after a successful save re-seeds the fields from the
 * persisted echo without an effect-driven state write.
 */
export function SelfServiceAttributesForm() {
  const { data: entries } = useQuery(myUserAttributesQueryOptions)

  if (!entries || entries.length === 0) {
    // Empty server response = render nothing (US-UA-005 scenario 3: a
    // non-self-editable attribute never appears on any user-facing view).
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
      // The refetch re-seeds the fields from the persisted echo (key remount).
      setErrors(Object.create(null))
      setSaveError(null)
      toast.success(m['user_attributes.self_saved']())
      // Guard against a cached refetch returning identical data: re-seed
      // directly from the response too.
      setValues(Object.fromEntries(data.attributes.map((entry) => [entry.name, [...entry.values]])))
    },
    onError: (mutationError) => {
      const resolved = resolveApiError(mutationError)
      if (resolved.code === 'attribute_validation_failed') {
        // Field-level messages from details.errors — the input values stay
        // editable; nothing was persisted (all-or-nothing).
        setErrors(mapAttributeValidationErrors(resolved.details))
        setSaveError(null)
        return
      }
      setErrors(Object.create(null))
      setSaveError(resolved.message ?? m['user_attributes.self_save_failed']())
    },
  })

  // One diff scan per render, shared by the save button and the submit —
  // not recomputed on every keystroke for the disabled state and again in
  // the handler.
  const payload = useMemo(() => buildChangedValuesPayload(initial, values), [initial, values])
  const hasChanges = payload !== null

  const handleSubmit = () => {
    if (payload === null) {
      // Nothing changed: no request leaves the page.
      setSaveError(null)
      return
    }
    // Client mirrors first (field-level instant feedback); the server stays
    // the authority — its 400 messages land on the same fields.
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
      <UserAttributesSection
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
        disabled={mutation.isPending || !hasChanges}
        data-testid="self-service-attributes-save-button"
      >
        {mutation.isPending ? m['user_attributes.saving']() : m['common.save']()}
      </Button>
    </section>
  )
}
