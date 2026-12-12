import { Label } from '@/components/ui/label'
import { m } from '@/paraglide/messages'
import type { UserAttributeEntryDto } from '@/lib/api-generated'
import { AttributeValuesEditor } from '@/components/shared/attribute-values-editor'
import type { AttributeValuesMap } from '@/lib/schemas/user-attributes'

/**
 * "Custom attributes" region of the user edit dialog (user-attributes,
 * US-UA-002). Controlled presentational block: the dialog owns the query,
 * the save order, and the error mapping; this component only renders the
 * region skeleton. canManage=false renders a read-only view — holders of
 * users.view alone still see the values (the "user detail" surface).
 */
export interface UserAttributesSectionProps {
  entries: UserAttributeEntryDto[]
  values: AttributeValuesMap
  onChange: (name: string, values: string[]) => void
  errors: Record<string, string>
  disabled?: boolean
  /** testid prefix for the field elements — 'user-attribute-' on the edit
   * dialog, 'my-attribute-' on the profile form. */
  testidPrefix?: string
}

export function UserAttributesSection({
  entries,
  values,
  onChange,
  errors,
  disabled = false,
  testidPrefix = 'user-attribute-',
}: UserAttributesSectionProps) {
  return (
    <div className="space-y-4 border-t border-border pt-4" data-testid="user-attributes-section">
      <div className="space-y-0.5">
        <Label>{m['user_attributes.section_title']()}</Label>
        <p className="text-xs text-muted-foreground">
          {disabled
            ? m['user_attributes.section_readonly_hint']()
            : m['user_attributes.section_hint']()}
        </p>
      </div>
      <AttributeValuesEditor
        entries={entries}
        values={values}
        onChange={onChange}
        errors={errors}
        disabled={disabled}
        testidPrefix={testidPrefix}
      />
    </div>
  )
}
