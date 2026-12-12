import { describe, it, expect } from 'vitest'
import { z } from 'zod'
import type { UserAttributeEntryDto } from '@/lib/api-generated'
import {
  attributeDefinitionSchema,
  buildAttributeValueSchema,
  buildAttributesRecordSchema,
  buildChangedValuesPayload,
  issuesToFieldErrors,
  mapAttributeValidationErrors,
  parseEnumOptions,
  parseMaxLength,
  toWirePayload,
  toWireValue,
} from '../user-attributes'

/**
 * Client-side mirror matrix.
 *
 * WHY: the client mirror exists for field-level feedback on submissions
 * that will DEFINITELY fail — it must never block values the server would
 * accept. The two drift modes this suite pins: a mirror that over-blocks
 * (regex, implicit server caps) and one that under-blocks (enum, declared
 * length, ASCII digit shapes, required-clear).
 */

function entry(overrides: Partial<UserAttributeEntryDto>): UserAttributeEntryDto {
  return {
    name: 'note',
    displayName: 'Note',
    valueType: 'string',
    required: false,
    maxLength: null,
    enumOptions: null,
    regex: null,
    multiValue: false,
    selfEditable: true,
    thirdPartyVisible: false,
    values: [],
    ...overrides,
  }
}

describe('attributeDefinitionSchema', () => {
  it('accepts a valid declaration and mirrors the name charset', () => {
    const parsed = attributeDefinitionSchema.safeParse({
      name: 'plan.v1_beta-2',
      displayName: 'Plan',
      valueType: 'string',
      required: false,
      maxLength: '32',
      enumOptions: 'free\npro',
      regex: '',
      multiValue: false,
      selfEditable: false,
      thirdPartyVisible: false,
    })
    expect(parsed.success).toBe(true)
  })

  it('rejects invalid names and display names (shape mirror)', () => {
    for (const name of ['plan x', 'plan:x', 'plän', 'x'.repeat(65)]) {
      const parsed = attributeDefinitionSchema.safeParse({
        name,
        displayName: 'D',
        valueType: 'string',
        required: false,
        maxLength: '',
        enumOptions: '',
        regex: '',
        multiValue: false,
        selfEditable: false,
        thirdPartyVisible: false,
      })
      expect(parsed.success, 'name ' + name).toBe(false)
    }
    const parsed = attributeDefinitionSchema.safeParse({
      name: 'ok',
      displayName: 'x'.repeat(101),
      valueType: 'string',
      required: false,
      maxLength: '',
      enumOptions: '',
      regex: '',
      multiValue: false,
      selfEditable: false,
      thirdPartyVisible: false,
    })
    expect(parsed.success).toBe(false)
  })

  it('rejects out-of-range maxLength, duplicate enum lines, oversized regex', () => {
    const base = {
      name: 'ok',
      displayName: 'D',
      valueType: 'string',
      required: false,
      multiValue: false,
      selfEditable: false,
      thirdPartyVisible: false,
    }
    for (const overrides of [
      { maxLength: '0' },
      { maxLength: '1025' },
      { maxLength: 'abc' },
      { enumOptions: 'a\na' },
      { regex: 'a'.repeat(257) },
    ]) {
      const parsed = attributeDefinitionSchema.safeParse({
        ...base,
        maxLength: '',
        enumOptions: '',
        regex: '',
        ...overrides,
      })
      expect(parsed.success, JSON.stringify(overrides)).toBe(false)
    }
  })

  it('parseEnumOptions / parseMaxLength convert form text to wire values', () => {
    expect(parseEnumOptions('')).toBeNull()
    expect(parseEnumOptions('  \n  ')).toBeNull()
    expect(parseEnumOptions('free\n pro \n\n')).toEqual(['free', 'pro'])
    expect(parseMaxLength('')).toBeNull()
    expect(parseMaxLength('32')).toBe(32)
    expect(parseMaxLength('abc')).toBeNull()
  })

  it('counts Unicode scalars, not UTF-16 code units (astral input the server accepts)', () => {
    // The server counts chars().count(); a UTF-16 .length mirror would
    // block 10 emoji on a maxLength=10 attribute (JS length 20) even though
    // the server accepts them — the mirror must never block a submission
    // the server would take.
    const tenEmoji = '😀'.repeat(10)
    const valueSchema = buildAttributesRecordSchema([entry({ maxLength: 10 })])
    expect(valueSchema.safeParse({ note: [tenEmoji] }).success).toBe(true)
    expect(valueSchema.safeParse({ note: ['😀'.repeat(11)] }).success).toBe(false)

    const nameParsed = attributeDefinitionSchema.safeParse({
      name: 'ok',
      displayName: '😀'.repeat(60), // 60 scalars ≤ 100; 120 code units would over-block
      valueType: 'string',
      required: false,
      maxLength: '',
      enumOptions: '',
      regex: '',
      multiValue: false,
      selfEditable: false,
      thirdPartyVisible: false,
    })
    expect(nameParsed.success).toBe(true)
    const asciiParsed = attributeDefinitionSchema.safeParse({
      name: 'ok',
      displayName: 'x'.repeat(101),
      valueType: 'string',
      required: false,
      maxLength: '',
      enumOptions: '',
      regex: '',
      multiValue: false,
      selfEditable: false,
      thirdPartyVisible: false,
    })
    expect(asciiParsed.success).toBe(false)
  })
})

describe('buildAttributeValueSchema', () => {
  it('mirrors the enum constraint', () => {
    const schema = buildAttributeValueSchema(entry({ enumOptions: ['free', 'pro'] }))
    expect(schema.safeParse(['free']).success).toBe(true)
    expect(schema.safeParse(['enterprise']).success).toBe(false)
  })

  it('mirrors only the DECLARED length cap — the implicit 256 default never blocks', () => {
    // No declared maxLength: a 256-char value passes the client mirror even
    // though the server default is 256 — the implicit cap is server-only.
    const undeclared = buildAttributeValueSchema(entry({}))
    expect(undeclared.safeParse(['x'.repeat(256)]).success).toBe(true)

    const declared = buildAttributeValueSchema(entry({ maxLength: 3 }))
    expect(declared.safeParse(['abc']).success).toBe(true)
    expect(declared.safeParse(['abcd']).success).toBe(false)
  })

  it('mirrors the ASCII integer and decimal shapes', () => {
    const integer = buildAttributeValueSchema(entry({ valueType: 'integer' }))
    expect(integer.safeParse(['42']).success).toBe(true)
    expect(integer.safeParse(['+7']).success).toBe(true)
    expect(integer.safeParse(['-13']).success).toBe(true)
    expect(integer.safeParse(['2.5']).success).toBe(false)
    expect(integer.safeParse(['1e5']).success).toBe(false)

    const decimal = buildAttributeValueSchema(entry({ valueType: 'decimal' }))
    expect(decimal.safeParse(['3.14']).success).toBe(true)
    expect(decimal.safeParse(['.5']).success).toBe(false)
    expect(decimal.safeParse(['5.']).success).toBe(false)
  })

  it('rejects multi-element on single-value and duplicates on multi-value', () => {
    const single = buildAttributeValueSchema(entry({}))
    expect(single.safeParse(['a', 'b']).success).toBe(false)

    const multi = buildAttributeValueSchema(entry({ multiValue: true }))
    expect(multi.safeParse(['a', 'b']).success).toBe(true)
    expect(multi.safeParse(['a', 'a']).success).toBe(false)
  })

  it('produces NO refinement for the declared regex (server-only rule)', () => {
    // A value that fails the declared pattern must still pass the client
    // mirror: JS RegExp and RE2 differ on legal patterns, so a mirror would
    // block values the server accepts. The rejection arrives as a server
    // 400 mapped onto the same field.
    const schema = buildAttributeValueSchema(entry({ regex: '^[a-z]+$' }))
    expect(schema.safeParse(['UPPERCASE']).success).toBe(true)
    // The implicit multi-value cap (20) is equally server-only.
    expect(schema.safeParse(['x'.repeat(25)]).success).toBe(true)
  })
})

describe('buildAttributesRecordSchema (payload validation)', () => {
  it('rejects clearing a required attribute, allows clearing others', () => {
    const entries = [entry({ name: 'req', required: true }), entry({ name: 'opt' })]
    const schema = buildAttributesRecordSchema(entries)
    const clearRequired = schema.safeParse({ req: null })
    expect(clearRequired.success).toBe(false)
    const clearOptional = schema.safeParse({ opt: null })
    expect(clearOptional.success).toBe(true)
  })

  it('maps per-key issues onto the attribute path (field-level feedback)', () => {
    const entries = [entry({ name: 'level', valueType: 'integer' })]
    const schema = buildAttributesRecordSchema(entries)
    const parsed = schema.safeParse({ level: ['2.5'] })
    expect(parsed.success).toBe(false)
    if (!parsed.success) {
      expect(String(parsed.error.issues[0]?.path[0])).toBe('level')
    }
  })
})

describe('buildChangedValuesPayload (change-key rule)', () => {
  it('omits untouched keys, submits null for explicit clears', () => {
    const initial = { plan: ['free'], tags: [], unset_required: [] }
    const current = { plan: ['pro'], tags: ['a'], unset_required: [] }
    const payload = buildChangedValuesPayload(initial, current)
    expect(payload).toEqual({ plan: ['pro'], tags: ['a'] })
  })

  it('an untouched never-set required attribute never enters the payload', () => {
    // DEC-007 closure: serializing every key would submit null for the
    // unset required attribute and get empty_value — blocking the save of
    // unrelated attributes until it is filled.
    const initial = { required_note: [] }
    const current = { required_note: [], other: ['x'] }
    const payload = buildChangedValuesPayload(initial, current)
    expect(payload).toEqual({ other: ['x'] })
    expect('required_note' in (payload ?? {})).toBe(false)
  })

  it('returns null when nothing changed (no request leaves the page)', () => {
    const state = { plan: ['free'] }
    expect(buildChangedValuesPayload(state, { ...state })).toBeNull()
  })

  it('toWireValue: single-value serializes as string, multi as array, clear as null', () => {
    const entries = [
      entry({ name: 'plan', multiValue: false }),
      entry({ name: 'tags', multiValue: true }),
    ]
    expect(toWireValue('plan', ['pro'], entries)).toBe('pro')
    expect(toWireValue('tags', ['a', 'b'], entries)).toEqual(['a', 'b'])
    expect(toWireValue('plan', null, entries)).toBeNull()
  })

  it('toWirePayload serializes the whole change-key payload (shared by both value forms)', () => {
    const entries = [
      entry({ name: 'plan', multiValue: false }),
      entry({ name: 'tags', multiValue: true }),
    ]
    const payload = { plan: ['pro'], tags: ['a', 'b'], gone: null }
    expect(toWirePayload(payload, entries)).toEqual({
      plan: 'pro',
      tags: ['a', 'b'],
      gone: null,
    })
  })

  it('keeps a "__proto__" attribute key (null-prototype payload)', () => {
    // Attribute names are server data; "__proto__" passes the server's name
    // charset. A plain object literal would route that key through the
    // [[Set]] prototype accessor and silently drop the change — the save
    // would no-op with a success toast.
    const initial = Object.fromEntries([['__proto__', ['old']]])
    const current = Object.fromEntries([['__proto__', ['new']]])
    const payload = buildChangedValuesPayload(initial, current)
    expect(payload).not.toBeNull()
    expect(Object.hasOwn(payload!, '__proto__')).toBe(true)
    expect(payload!['__proto__']).toEqual(['new'])
  })

  it('issuesToFieldErrors keeps a "__proto__" field key', () => {
    // Note: zod's own record parsing hardens against prototype pollution
    // and drops the key — the mirror's per-key superRefine never sees it.
    // The error→map step is exercised directly with a hand-built error,
    // as it also handles the server-error channel (mapAttributeValidation
    // Errors) where attribute names arrive verbatim.
    const error = new z.ZodError([
      { code: 'custom', path: ['__proto__'], message: 'must not be empty' },
    ])
    const fieldErrors = issuesToFieldErrors(error)
    expect(Object.hasOwn(fieldErrors, '__proto__')).toBe(true)
    expect(fieldErrors['__proto__']).toBe('must not be empty')
  })

  it('issuesToFieldErrors: first issue per field wins (same rule as the server-error mirror)', () => {
    const schema = buildAttributesRecordSchema([
      entry({ name: 'level', valueType: 'integer' }),
      entry({ name: 'note', required: true }),
    ])
    const parsed = schema.safeParse({ level: ['abc'], note: null })
    expect(parsed.success).toBe(false)
    const fieldErrors = issuesToFieldErrors(parsed.error!)
    expect(fieldErrors['level']).toBeDefined()
    expect(fieldErrors['note']).toBeDefined()
    // One message per field, even when a field carries several issues.
    expect(Object.keys(fieldErrors).sort()).toEqual(['level', 'note'])
  })
})

describe('mapAttributeValidationErrors (server 400 → per-field)', () => {
  it('merges details.errors onto attribute names, first failure per field', () => {
    const mapped = mapAttributeValidationErrors({
      errors: [
        { attribute: 'level', reason: 'not_integer', message: 'must be an integer' },
        { attribute: 'level', reason: 'too_long', message: 'too long' },
        { attribute: 'plan', reason: 'regex_mismatch', message: 'pattern mismatch' },
      ],
    })
    expect(mapped).toEqual({
      level: 'must be an integer',
      plan: 'pattern mismatch',
    })
  })

  it('tolerates non-object details and non-array errors', () => {
    expect(mapAttributeValidationErrors(null)).toEqual({})
    expect(mapAttributeValidationErrors({})).toEqual({})
    expect(mapAttributeValidationErrors({ errors: 'nope' })).toEqual({})
    expect(mapAttributeValidationErrors({ errors: [null, 5, {}] })).toEqual({})
  })
})
