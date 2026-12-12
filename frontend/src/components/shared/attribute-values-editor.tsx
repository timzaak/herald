import { Label } from '@/components/ui/label'
import { Input } from '@/components/ui/input'
import { Button } from '@/components/ui/button'
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui/select'
import { m } from '@/paraglide/messages'
import type { UserAttributeEntryDto } from '@/lib/api-generated'
import type { AttributeValuesMap } from '@/lib/schemas/user-attributes'

/**
 * Shared attribute value field renderer:
 * enum attributes render as select controls (invalid options are
 * structurally un-enterable), multi-value attributes as row editors,
 * everything else as text inputs (integer/decimal shapes validated on
 * submit by the schema mirror). One renderer serves the user-edit dialog
 * and the self-service profile form, so control semantics cannot drift.
 */

export interface AttributeValuesEditorProps {
  entries: UserAttributeEntryDto[]
  values: AttributeValuesMap
  onChange: (name: string, values: string[]) => void
  errors: Record<string, string>
  disabled?: boolean
  testidPrefix: string
}

export function AttributeValuesEditor({
  entries,
  values,
  onChange,
  errors,
  disabled = false,
  testidPrefix,
}: AttributeValuesEditorProps) {
  return (
    <div className="space-y-4">
      {entries.map((entry) => {
        const current = values[entry.name] ?? []
        const error = errors[entry.name]
        const fieldId = 'attribute-' + entry.name
        return (
          <div key={entry.name} className="space-y-2">
            <Label htmlFor={fieldId}>
              {entry.displayName}
              {entry.required && <span className="text-destructive">*</span>}
            </Label>
            {entry.multiValue ? (
              <MultiValueField
                entry={entry}
                current={current}
                onChange={onChange}
                disabled={disabled}
                testidPrefix={testidPrefix}
                fieldId={fieldId}
              />
            ) : entry.enumOptions != null ? (
              <div className="flex items-center gap-2">
                <Select
                  value={current[0] ?? ''}
                  onValueChange={(value) => onChange(entry.name, [value])}
                  disabled={disabled}
                >
                  <SelectTrigger
                    id={fieldId}
                    disabled={disabled}
                    className="flex-1"
                    data-testid={testidPrefix + entry.name + '-select'}
                  >
                    <SelectValue placeholder={m['user_attributes.select_placeholder']()} />
                  </SelectTrigger>
                  <SelectContent>
                    {entry.enumOptions.map((option) => (
                      <SelectItem key={option} value={option}>
                        {option}
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
                {current.length > 0 && !entry.required && (
                  <Button
                    type="button"
                    variant="ghost"
                    size="sm"
                    onClick={() => onChange(entry.name, [])}
                    disabled={disabled}
                    aria-label={m['user_attributes.clear_value']()}
                    data-testid={testidPrefix + entry.name + '-clear'}
                  >
                    ×
                  </Button>
                )}
              </div>
            ) : (
              <Input
                id={fieldId}
                value={current[0] ?? ''}
                onChange={(event) =>
                  onChange(entry.name, event.target.value === '' ? [] : [event.target.value])
                }
                disabled={disabled}
                inputMode="text"
                data-testid={testidPrefix + entry.name + '-input'}
              />
            )}
            {error && (
              <p
                className="text-sm text-destructive"
                data-testid={testidPrefix + entry.name + '-error'}
              >
                {error}
              </p>
            )}
          </div>
        )
      })}
    </div>
  )
}

function MultiValueField({
  entry,
  current,
  onChange,
  disabled,
  testidPrefix,
  fieldId,
}: {
  entry: UserAttributeEntryDto
  current: string[]
  onChange: (name: string, values: string[]) => void
  disabled: boolean
  testidPrefix: string
  fieldId: string
}) {
  const updateRow = (index: number, value: string) => {
    const next = [...current]
    next[index] = value
    onChange(entry.name, next)
  }
  const removeRow = (index: number) => {
    onChange(
      entry.name,
      current.filter((_, i) => i !== index)
    )
  }
  const addRow = () => {
    onChange(entry.name, [...current, ''])
  }
  const rowId = (index: number) => fieldId + '-row-' + String(index)
  return (
    <div className="space-y-2">
      {current.map((value, index) =>
        entry.enumOptions != null ? (
          <div key={rowId(index)} className="flex items-center gap-2">
            <Select
              value={value}
              onValueChange={(next) => updateRow(index, next)}
              disabled={disabled}
            >
              <SelectTrigger
                id={rowId(index)}
                disabled={disabled}
                className="flex-1"
                data-testid={testidPrefix + entry.name + '-value-' + String(index)}
              >
                <SelectValue placeholder={m['user_attributes.select_placeholder']()} />
              </SelectTrigger>
              <SelectContent>
                {entry.enumOptions.map((option) => (
                  <SelectItem key={option} value={option}>
                    {option}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
            <Button
              type="button"
              variant="ghost"
              size="sm"
              onClick={() => removeRow(index)}
              disabled={disabled}
              aria-label={m['user_attributes.remove_row']()}
              data-testid={testidPrefix + entry.name + '-row-' + String(index) + '-remove'}
            >
              ×
            </Button>
          </div>
        ) : (
          <div key={rowId(index)} className="flex items-center gap-2">
            <Input
              id={rowId(index)}
              value={value}
              onChange={(event) => updateRow(index, event.target.value)}
              disabled={disabled}
              data-testid={testidPrefix + entry.name + '-value-' + String(index)}
            />
            <Button
              type="button"
              variant="ghost"
              size="sm"
              onClick={() => removeRow(index)}
              disabled={disabled}
              aria-label={m['user_attributes.remove_row']()}
              data-testid={testidPrefix + entry.name + '-row-' + String(index) + '-remove'}
            >
              ×
            </Button>
          </div>
        )
      )}
      <Button
        type="button"
        variant="outline"
        size="sm"
        onClick={addRow}
        disabled={disabled}
        data-testid={testidPrefix + entry.name + '-add-row'}
      >
        {m['user_attributes.add_row']()}
      </Button>
    </div>
  )
}
