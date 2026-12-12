import { z } from 'zod'
import { m } from '@/paraglide/messages'
import type { UserAttributeEntryDto } from '@/lib/api-generated'

/**
 * Client-side mirrors of the server's attribute validation rules. The
 * server is the authority — these only
 * intercept submissions that will DEFINITELY fail, for field-level feedback.
 * Deliberately NOT mirrored:
 * - the declared regex (JS RegExp and the server's RE2 differ on legal
 *   patterns; a mismatched mirror would block values the server accepts),
 * - the implicit server caps (default length 256, 20 multi-value items) —
 *   a value past those still submits and gets a precise per-field server
 *   error instead of a client-side guess.
 */

const nameShape = z
  .string()
  .min(1, { error: () => m['user_attributes.name_required']() })
  .max(64, { error: () => m['user_attributes.name_too_long']() })
  .regex(/^[A-Za-z0-9._-]+$/, { error: () => m['user_attributes.name_invalid_chars']() })

const displayNameShape = z
  .string()
  .min(1, { error: () => m['user_attributes.display_name_required']() })
  // Unicode-scalar count ([...s].length), NOT .max() (UTF-16 code units):
  // the server counts chars().count(), so an astral-heavy name would be
  // over-blocked by a code-unit check — the mirror must never block a
  // submission the server would accept.
  .refine((raw) => [...raw].length <= 100, {
    error: () => m['user_attributes.display_name_too_long'](),
  })

// The numeric field is kept as text in the form and parsed here: '' = not
// declared (server default), anything else must be an integer in 1..1024.
const maxLengthShape = z
  .string()
  .refine(
    (raw) => raw === '' || (/^[0-9]+$/.test(raw) && Number(raw) >= 1 && Number(raw) <= 1024),
    {
      error: () => m['user_attributes.max_length_invalid'](),
    }
  )

// One enum option per line; empty lines and duplicates are rejected (the
// server rejects the same on save — this is the instant-feedback mirror).
const enumOptionsShape = z.string().superRefine((raw, ctx) => {
  const lines = raw
    .split('\n')
    .map((line) => line.trim())
    .filter((line) => line.length > 0)
  if (raw.trim().length === 0) return
  const seen = new Set<string>()
  for (const line of lines) {
    if (seen.has(line)) {
      ctx.addIssue({
        code: z.ZodIssueCode.custom,
        message: m['user_attributes.enum_options_duplicate'](),
        path: [],
      })
      return
    }
    seen.add(line)
  }
})

const regexShape = z
  .string()
  // Unicode-scalar count, same reason as displayNameShape (server counts
  // chars().count()).
  .refine((raw) => [...raw].length <= 256, {
    error: () => m['user_attributes.regex_too_long'](),
  })
  // No client-side compile check: a bad pattern gets a precise server 400
  // (invalid_attribute_definition) instead of a JS-engine guess.
  .refine((raw) => raw.length === 0 || raw.trim().length > 0, {
    error: () => m['user_attributes.regex_invalid'](),
  })

const switchesShape = {
  required: z.boolean(),
  multiValue: z.boolean(),
  selfEditable: z.boolean(),
  thirdPartyVisible: z.boolean(),
}

export const attributeDefinitionSchema = z.object({
  name: nameShape,
  displayName: displayNameShape,
  valueType: z.enum(['string', 'integer', 'decimal']),
  maxLength: maxLengthShape,
  enumOptions: enumOptionsShape,
  regex: regexShape,
  ...switchesShape,
})

export type AttributeDefinitionFormValues = z.infer<typeof attributeDefinitionSchema>

/** Parse the textarea into wire enum options (null when none declared). */
export function parseEnumOptions(raw: string): string[] | null {
  const lines = raw
    .split('\n')
    .map((line) => line.trim())
    .filter((line) => line.length > 0)
  return lines.length > 0 ? lines : null
}

/** Parse the maxLength text field into the wire value (null = default). */
export function parseMaxLength(raw: string): number | null {
  if (raw === '' || !/^[0-9]+$/.test(raw)) return null
  return Number(raw)
}

/** A user's editable value set for one attribute: [] = unset / cleared. */
export type AttributeValuesMap = Record<string, string[]>

const INTEGER_PATTERN = /^[+-]?[0-9]+$/
const DECIMAL_PATTERN = /^[+-]?[0-9]+(\.[0-9]+)?$/

function perItemChecks(
  entry: Pick<UserAttributeEntryDto, 'name' | 'valueType' | 'enumOptions' | 'maxLength'>
): (value: string, ctx: z.RefinementCtx) => void {
  return (value, ctx) => {
    if (value.length === 0) {
      ctx.addIssue({
        code: z.ZodIssueCode.custom,
        message: m['user_attributes.validation_empty_value'](),
      })
      return
    }
    if (entry.maxLength != null && [...value].length > entry.maxLength) {
      ctx.addIssue({
        code: z.ZodIssueCode.custom,
        message: m['user_attributes.validation_too_long']({ max: entry.maxLength }),
      })
      return
    }
    if (entry.enumOptions != null && !entry.enumOptions.includes(value)) {
      ctx.addIssue({
        code: z.ZodIssueCode.custom,
        message: m['user_attributes.validation_not_in_enum'](),
      })
      return
    }
    if (entry.valueType === 'integer' && !INTEGER_PATTERN.test(value)) {
      ctx.addIssue({
        code: z.ZodIssueCode.custom,
        message: m['user_attributes.validation_not_integer'](),
      })
      return
    }
    if (entry.valueType === 'decimal' && !DECIMAL_PATTERN.test(value)) {
      ctx.addIssue({
        code: z.ZodIssueCode.custom,
        message: m['user_attributes.validation_not_decimal'](),
      })
    }
  }
}

/**
 * Mirror of one attribute's value rules. Single-valued attributes cap at one
 * element (declared multiValue = false); per-item checks mirror the enum,
 * the DECLARED length cap, and the ASCII digit shapes. The declared regex
 * is never mirrored here (server-only — see the module doc).
 */
export function buildAttributeValueSchema(
  entry: Pick<
    UserAttributeEntryDto,
    'name' | 'valueType' | 'enumOptions' | 'maxLength' | 'multiValue'
  >
) {
  const item = z.string().superRefine(perItemChecks(entry))
  return z.array(item).superRefine((values, ctx) => {
    if (!entry.multiValue && values.length > 1) {
      ctx.addIssue({
        code: z.ZodIssueCode.custom,
        message: m['user_attributes.validation_multiple_values_not_allowed'](),
      })
      return
    }
    const seen = new Set<string>()
    for (const value of values) {
      if (seen.has(value)) {
        ctx.addIssue({
          code: z.ZodIssueCode.custom,
          message: m['user_attributes.validation_duplicate_value'](),
        })
        return
      }
      seen.add(value)
    }
  })
}

/**
 * Payload of a merge write: the changed keys only (change-key rule), with
 * null = explicit clear. Schema validates the changed keys against the
 * entries' declared rules — including the required-clear rejection.
 */
export type AttributeValuesPayload = Record<string, string[] | null>

export function buildAttributesRecordSchema(
  entries: Array<
    Pick<
      UserAttributeEntryDto,
      'name' | 'required' | 'valueType' | 'enumOptions' | 'maxLength' | 'multiValue'
    >
  >
) {
  const byName = new Map(entries.map((entry) => [entry.name, entry]))
  return z.record(z.string(), z.array(z.string()).nullable()).superRefine((payload, ctx) => {
    for (const [name, value] of Object.entries(payload)) {
      const entry = byName.get(name)
      if (!entry) continue
      if (value === null) {
        if (entry.required) {
          ctx.addIssue({
            code: z.ZodIssueCode.custom,
            message: m['user_attributes.validation_empty_value'](),
            path: [name],
          })
        }
        continue
      }
      const parsed = buildAttributeValueSchema(entry).safeParse(value)
      if (!parsed.success) {
        for (const issue of parsed.error.issues) {
          ctx.addIssue({
            code: z.ZodIssueCode.custom,
            message: issue.message,
            path: [name],
          })
        }
      }
    }
  })
}

/**
 * The merge-write dirty predicate: same length and position-wise equality.
 * Order matters — the server treats ["a","b"] and ["b","a"] as different
 * values, so "changed" means a positional difference, not a set difference.
 * Shared by buildChangedValuesPayload (payload keys) and the edit dialog's
 * re-seed effect (which local edits survive a refetch): the two must never
 * drift, or a key kept as "dirty" could be dropped from the payload.
 */
export function valuesChanged(before: string[], after: string[]): boolean {
  return after.length !== before.length || after.some((v, i) => v !== before[i])
}

/**
 * Build the merge-write payload from the change-key rule: only attributes
 * whose value differs from the loaded state are included — untouched keys
 * are omitted (the merge leaves them alone), an explicit clear (empty
 * array) submits null. Consequence of the required rule (DEC-007): an
 * untouched, never-set required attribute never enters the payload, so it
 * cannot block saving the other attributes.
 */
export function buildChangedValuesPayload(
  initial: AttributeValuesMap,
  current: AttributeValuesMap
): AttributeValuesPayload | null {
  // Null prototype: attribute names are server data and "__proto__" is a
  // legal name — a plain object literal would route that key through the
  // [[Set]] prototype accessor and silently drop the change.
  const payload = Object.create(null) as AttributeValuesPayload
  let changed = false
  for (const [name, values] of Object.entries(current)) {
    const before = initial[name] ?? []
    if (valuesChanged(before, values)) {
      changed = true
      payload[name] = values.length > 0 ? values : null
    }
  }
  return changed ? payload : null
}

/** Serialize one payload entry to its wire union shape. */
export function toWireValue(
  name: string,
  value: string[] | null,
  entries: Array<{ name: string; multiValue: boolean }>
): string | string[] | null {
  if (value === null) return null
  const entry = entries.find((candidate) => candidate.name === name)
  if (!entry?.multiValue && value.length === 1) return value[0]
  return value
}

/** Serialize a whole change-key payload to the wire union shape. */
export function toWirePayload(
  payload: AttributeValuesPayload,
  entries: Array<{ name: string; multiValue: boolean }>
): Record<string, string | string[] | null> {
  return Object.fromEntries(
    Object.entries(payload).map(([name, value]) => [name, toWireValue(name, value, entries)])
  )
}

/**
 * Collapse a zod result's issues into per-field messages — first issue per
 * field wins (each field renders one message; the server-error mirror
 * mapAttributeValidationErrors follows the same rule).
 */
export function issuesToFieldErrors(error: z.ZodError): Record<string, string> {
  // Null prototype — see buildChangedValuesPayload ("__proto__" is a legal
  // attribute name; a plain literal's `in` guard and [[Set]] would eat it).
  const fieldErrors = Object.create(null) as Record<string, string>
  for (const issue of error.issues) {
    const key = String(issue.path[0] ?? '')
    if (key && !(key in fieldErrors)) fieldErrors[key] = issue.message
  }
  return fieldErrors
}

// Server error mapping: 400 attribute_validation_failed → per-field text.

interface ServerValidationError {
  attribute: string
  reason: string
  message: string
}

/**
 * Map the server's 'details.errors[]' of a 400 attribute_validation_failed
 * onto per-field messages. Server-only reasons (regex_mismatch, too_long on
 * the implicit cap, too_many_values) flow through the same channel: their
 * message is the server's authoritative text.
 */
export function mapAttributeValidationErrors(details: unknown): Record<string, string> {
  if (details == null || typeof details !== 'object') return {}
  const errors = (details as { errors?: unknown }).errors
  if (!Array.isArray(errors)) return {}
  // Null prototype — see buildChangedValuesPayload.
  const mapped = Object.create(null) as Record<string, string>
  for (const item of errors) {
    if (item == null || typeof item !== 'object') continue
    const candidate = item as Partial<ServerValidationError>
    if (typeof candidate.attribute !== 'string' || typeof candidate.message !== 'string') {
      continue
    }
    // First failure per attribute wins; the server reports all reasons, the
    // field renders one message (same as the client-side mirror).
    if (!(candidate.attribute in mapped)) {
      mapped[candidate.attribute] = candidate.message
    }
  }
  return mapped
}
