import type { EmailTemplateSlotResponse } from '@/lib/api-generated'

export function makeEmailTemplateSlot(
  kind: string,
  source: string,
  locale?: string,
  overrides: Partial<EmailTemplateSlotResponse> = {}
): EmailTemplateSlotResponse {
  const templateType = locale ? `${kind}:${locale}` : kind
  return {
    templateType,
    kind,
    locale: locale ?? null,
    source,
    updatedAt: source === 'tenant' ? '2026-12-01T00:00:00.000Z' : null,
    effective: {
      subject: `Subject ${templateType}`,
      text: `Text ${templateType}`,
      html: `<p>html ${templateType}</p>`,
    },
    builtinDefault: {
      subject: `Builtin ${kind}`,
      text: `Builtin text ${kind}`,
      html: `<p>builtin ${kind}</p>`,
    },
    ...overrides,
  }
}

export function makeEmailTemplateList(): EmailTemplateSlotResponse[] {
  return [
    makeEmailTemplateSlot('verify_email', 'tenant'),
    makeEmailTemplateSlot('verify_email', 'tenant', 'zh-CN'),
    makeEmailTemplateSlot('reset_password', 'global'),
    makeEmailTemplateSlot('change_email', 'builtin'),
    makeEmailTemplateSlot('email_changed', 'builtin'),
    makeEmailTemplateSlot('login_otp', 'builtin'),
  ]
}
