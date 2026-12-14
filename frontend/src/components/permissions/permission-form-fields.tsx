import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Textarea } from '@/components/ui/textarea'
import { m } from '@/paraglide/messages'
import { PermissionFieldError } from './permission-field-error'

interface PermissionFormFieldsProps {
  // eslint-disable-next-line @typescript-eslint/no-explicit-any -- shared wrapper over the repository's typed form instances (same as TextField)
  form: any
  /** Field ids and data-testids derive from these prefixes. */
  idPrefix: string
  testIdPrefix: string
  /** Create-only: suggest known resources while typing so new names reuse them. */
  datalistId?: string
  datalistResources?: string[]
  resourcePlaceholder?: string
  actionPlaceholder?: string
  /** Edit-only: built-in permissions keep resource/action read-only and explain why. */
  nameDisabled?: boolean
  /** Built-in permissions are fully immutable on the backend — no field saves. */
  descriptionDisabled?: boolean
  /** Create-only: format hint under the resource input. */
  showResourceHelp?: boolean
}

/**
 * resource/action/description field blocks shared by the create and edit
 * permission dialogs. The dialogs keep their own mutation, reset wiring,
 * built-in alert and footer — only the field markup lives here so layout and
 * error rendering cannot drift between the two.
 */
export function PermissionFormFields({
  form,
  idPrefix,
  testIdPrefix,
  datalistId,
  datalistResources,
  resourcePlaceholder,
  actionPlaceholder,
  nameDisabled = false,
  descriptionDisabled = false,
  showResourceHelp = false,
}: PermissionFormFieldsProps) {
  return (
    <>
      <form.Field
        name="resource"
        children={(
          field: any // eslint-disable-line @typescript-eslint/no-explicit-any -- generic field component (form is the untyped shared wrapper input)
        ) => (
          <div className="space-y-2">
            <Label htmlFor={`${idPrefix}-resource`}>{m['permissions.resource_label']()}</Label>
            <Input
              id={`${idPrefix}-resource`}
              type="text"
              list={datalistId}
              placeholder={resourcePlaceholder}
              value={field.state.value ?? ''}
              onChange={(e) => field.handleChange(e.target.value)}
              disabled={nameDisabled}
              data-testid={`${testIdPrefix}-resource-input`}
            />
            {datalistId && datalistResources ? (
              <datalist id={datalistId}>
                {datalistResources.map((resource) => (
                  <option key={resource} value={resource} />
                ))}
              </datalist>
            ) : null}
            <PermissionFieldError field={field} form={form} />
            {showResourceHelp ? (
              <p className="text-xs text-muted-foreground">{m['permissions.resource_help']()}</p>
            ) : null}
          </div>
        )}
      />

      <form.Field
        name="action"
        children={(
          field: any // eslint-disable-line @typescript-eslint/no-explicit-any -- generic field component (form is the untyped shared wrapper input)
        ) => (
          <div className="space-y-2">
            <Label htmlFor={`${idPrefix}-action`}>{m['permissions.action_label']()}</Label>
            <Input
              id={`${idPrefix}-action`}
              type="text"
              placeholder={actionPlaceholder}
              value={field.state.value ?? ''}
              onChange={(e) => field.handleChange(e.target.value)}
              disabled={nameDisabled}
              data-testid={`${testIdPrefix}-action-input`}
            />
            <PermissionFieldError field={field} form={form} />
            {nameDisabled ? (
              <p className="text-xs text-muted-foreground">
                {m['permissions.builtin_name_disabled']()}
              </p>
            ) : null}
          </div>
        )}
      />

      <form.Field
        name="description"
        children={(
          field: any // eslint-disable-line @typescript-eslint/no-explicit-any -- generic field component (form is the untyped shared wrapper input)
        ) => (
          <div className="space-y-2">
            <Label htmlFor={`${idPrefix}-description`}>{m['common.description']()}</Label>
            <Textarea
              id={`${idPrefix}-description`}
              placeholder={m['permissions.description_placeholder']()}
              value={field.state.value ?? ''}
              onChange={(e) => field.handleChange(e.target.value)}
              rows={3}
              disabled={descriptionDisabled}
              data-testid={`${testIdPrefix}-description-input`}
            />
            <PermissionFieldError field={field} form={form} />
          </div>
        )}
      />
    </>
  )
}
