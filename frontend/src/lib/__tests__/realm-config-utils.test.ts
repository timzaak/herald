/**
 * @vitest-environment jsdom
 */
import { describe, it, expect } from 'vitest'
import { clearedEmailConfigKeys, clearedSmsConfigKeys } from '../realm-config-utils'
import type { EmailConfigForm, SmsConfigForm } from '@/lib/schemas/realm-config'

/**
 * Cleared-row semantics (#17): the upsert rejects empty `config_value`, so a
 * cleared saved value can only leave via a row delete — these tests pin the
 * key selection, or the stale value silently stays in effect.
 */

const savedEmail: EmailConfigForm = {
  provider: 'smtp',
  fromAddress: 'no-reply@example.test',
  smtpHost: 'smtp.example.test',
  smtpPort: '587',
  smtpUsername: 'mailer',
  smtpPassword: '••••••••',
  smtpEncryption: 'starttls',
}

const savedSms: SmsConfigForm = {
  provider: 'twilio',
  twilioAccountSid: 'AC123',
  twilioAuthToken: '••••••••',
  twilioFrom: '+15017122661',
  twilioContentSid: 'HX123',
}

describe('clearedEmailConfigKeys', () => {
  it('lists a saved field the form emptied — its row must be deleted or the stored value stays in effect', () => {
    const cleared = clearedEmailConfigKeys({ ...savedEmail, smtpUsername: '' }, savedEmail)
    expect(cleared).toEqual(['smtp_username'])
  })

  it('lists nothing for a realm that never saved the field — there is no row to delete', () => {
    const cleared = clearedEmailConfigKeys(
      { ...savedEmail, smtpUsername: undefined },
      {
        ...savedEmail,
        smtpUsername: undefined,
      }
    )
    expect(cleared).toEqual([])
  })

  it('never lists secrets: blank means "keep existing" (the masked value never round-trips)', () => {
    const cleared = clearedEmailConfigKeys({ ...savedEmail, smtpPassword: '' }, savedEmail)
    expect(cleared).toEqual([])
  })
})

describe('clearedSmsConfigKeys', () => {
  it('lists a saved field the form emptied — its row must be deleted or sends keep using it', () => {
    const cleared = clearedSmsConfigKeys({ ...savedSms, twilioContentSid: '' }, savedSms)
    expect(cleared).toEqual(['twilio_content_sid'])
  })

  it('lists nothing when nothing saved was cleared', () => {
    expect(clearedSmsConfigKeys(savedSms, savedSms)).toEqual([])
  })
})
