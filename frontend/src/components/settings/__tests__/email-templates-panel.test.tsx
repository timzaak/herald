import { describe, it, expect, vi, beforeEach } from 'vitest'
import { screen, waitFor, within } from '@testing-library/react'
import { userEvent } from '@testing-library/user-event'
import { EmailTemplatesPanel } from '../email-templates-panel'
import { renderWithProviders } from '@/test/utils/render'
import { makeEmailTemplateList, makeEmailTemplateSlot } from '@/test/fixtures/email-templates'
import type { EmailTemplateSlotResponse } from '@/lib/api-generated'

vi.mock('@/lib/api-generated/sdk.gen', () => ({
  listEmailTemplates: vi.fn(),
  upsertEmailTemplate: vi.fn(),
  deleteEmailTemplate: vi.fn(),
  previewEmailTemplate: vi.fn(),
}))

vi.mock('sonner', () => ({
  toast: {
    success: vi.fn(),
    error: vi.fn(),
  },
}))

import {
  listEmailTemplates,
  upsertEmailTemplate,
  deleteEmailTemplate,
  previewEmailTemplate,
} from '@/lib/api-generated/sdk.gen'
import { toast } from 'sonner'

describe('EmailTemplatesPanel', () => {
  let user: ReturnType<typeof userEvent.setup>
  // The mocked list reads this array live: tests reassign it to model server
  // state changing, so the invalidation refetch observes the change.
  let list: EmailTemplateSlotResponse[]

  beforeEach(() => {
    user = userEvent.setup({ delay: null })
    list = makeEmailTemplateList()
    vi.mocked(listEmailTemplates).mockImplementation(
      async () => ({ data: list, error: undefined }) as never
    )
  })

  it('GIVEN slots with tenant/global/builtin sources WHEN rendering THEN each slot row shows its own source badge and tenant rows show updated_at (US-ET-001)', async () => {
    renderWithProviders(<EmailTemplatesPanel realmId="test-realm" canManage />)

    // A wrong badge would convince an admin their customization is live
    // when it is not — each row must reflect its own slot.
    expect(await screen.findByTestId('email-template-slot-verify_email-source')).toHaveTextContent(
      'Custom'
    )
    expect(screen.getByTestId('email-template-slot-verify_email:zh-CN-source')).toHaveTextContent(
      'Custom'
    )
    expect(screen.getByTestId('email-template-slot-reset_password-source')).toHaveTextContent(
      'Global'
    )
    expect(screen.getByTestId('email-template-slot-change_email-source')).toHaveTextContent(
      'Built-in default'
    )
    expect(
      screen.getByTestId('email-template-slot-verify_email:zh-CN-updated-at')
    ).toBeInTheDocument()
    expect(
      screen.queryByTestId('email-template-slot-reset_password-updated-at')
    ).not.toBeInTheDocument()
  })

  it('GIVEN the contract list of 5 kinds plus one variant WHEN rendering THEN cards render 1:1 with the response order and no client-side filtering (US-ET-001)', async () => {
    renderWithProviders(<EmailTemplatesPanel realmId="test-realm" canManage />)

    await screen.findByTestId('email-template-card-verify_email')

    const verifyCard = screen.getByTestId('email-template-card-verify_email')
    const baseRow = within(verifyCard).getByTestId('email-template-slot-verify_email')
    const variantRow = within(verifyCard).getByTestId('email-template-slot-verify_email:zh-CN')
    expect(
      baseRow.compareDocumentPosition(variantRow) & Node.DOCUMENT_POSITION_FOLLOWING
    ).toBeTruthy()
    expect(
      within(screen.getByTestId('email-template-card-reset_password')).getByTestId(
        'email-template-slot-reset_password'
      )
    ).toBeInTheDocument()
    ;['change_email', 'email_changed', 'login_otp'].forEach((kind) => {
      expect(screen.getByTestId(`email-template-card-${kind}`)).toBeInTheDocument()
    })
  })

  it('GIVEN a builtin slot WHEN opening the editor THEN the draft seeds with the builtin default content (US-ET-001)', async () => {
    renderWithProviders(<EmailTemplatesPanel realmId="test-realm" canManage />)

    await user.click(await screen.findByTestId('email-template-slot-login_otp-edit-button'))

    const subjectInput = (await screen.findByTestId(
      'email-template-editor-dialog-subject-input'
    )) as HTMLInputElement
    expect(subjectInput.value).toBe('Subject login_otp')
    expect(screen.getByTestId('email-template-editor-dialog-locale-value')).toHaveTextContent(
      'Default'
    )
  })

  it('GIVEN an edited draft WHEN saving THEN the PUT carries the slot path + draft body, toasts, closes the dialog and the refreshed list shows tenant source (US-ET-002)', async () => {
    renderWithProviders(<EmailTemplatesPanel realmId="test-realm" canManage />)

    await user.click(await screen.findByTestId('email-template-slot-login_otp-edit-button'))
    const subjectInput = (await screen.findByTestId(
      'email-template-editor-dialog-subject-input'
    )) as HTMLInputElement
    await user.clear(subjectInput)
    await user.type(subjectInput, 'My branded subject')

    vi.mocked(upsertEmailTemplate).mockResolvedValue({
      data: makeEmailTemplateSlot('login_otp', 'tenant'),
      error: undefined,
    } as never)
    list = list.map((slot) =>
      slot.templateType === 'login_otp' ? makeEmailTemplateSlot('login_otp', 'tenant') : slot
    )

    await user.click(screen.getByTestId('email-template-editor-dialog-save-button'))

    expect(upsertEmailTemplate).toHaveBeenCalledWith({
      path: { templateType: 'login_otp' },
      body: {
        subject: 'My branded subject',
        text: 'Text login_otp',
        html: '<p>html login_otp</p>',
      },
    })
    await waitFor(() => expect(toast.success).toHaveBeenCalledTimes(1))
    expect(screen.queryByTestId('email-template-editor-dialog-save-button')).not.toBeInTheDocument()
    await waitFor(() =>
      expect(screen.getByTestId('email-template-slot-login_otp-source')).toHaveTextContent('Custom')
    )
  })

  it('GIVEN the server rejects the draft with 400 {field,message} WHEN saving THEN the field error renders inline, the draft stays and the dialog stays open (US-ET-002)', async () => {
    renderWithProviders(<EmailTemplatesPanel realmId="test-realm" canManage />)

    await user.click(await screen.findByTestId('email-template-slot-login_otp-edit-button'))
    const subjectInput = (await screen.findByTestId(
      'email-template-editor-dialog-subject-input'
    )) as HTMLInputElement
    await user.clear(subjectInput)
    await user.type(subjectInput, 'Bad unknown-var draft')

    vi.mocked(upsertEmailTemplate).mockResolvedValue({
      data: undefined,
      error: { field: 'text', message: 'unknown variable {{unknown}}' },
      response: { status: 400 },
    } as never)

    await user.click(screen.getByTestId('email-template-editor-dialog-save-button'))

    // Rejected saves must not force the admin to re-type the whole template.
    expect(
      await screen.findByTestId('email-template-editor-dialog-field-error-text')
    ).toHaveTextContent('unknown variable {{unknown}}')
    expect(
      (screen.getByTestId('email-template-editor-dialog-subject-input') as HTMLInputElement).value
    ).toBe('Bad unknown-var draft')
    expect(toast.success).not.toHaveBeenCalled()
    expect(toast.error).not.toHaveBeenCalled()
    expect(screen.getByTestId('email-template-editor-dialog-save-button')).toBeInTheDocument()
  })

  it('GIVEN a 403 save rejection WHEN saving THEN the dedicated forbidden toast fires (not the raw server string)', async () => {
    renderWithProviders(<EmailTemplatesPanel realmId="test-realm" canManage />)

    await user.click(await screen.findByTestId('email-template-slot-login_otp-edit-button'))
    vi.mocked(upsertEmailTemplate).mockResolvedValue({
      data: undefined,
      error: { code: 'forbidden', message: 'no permission' },
      response: { status: 403 },
    } as never)

    await user.click(screen.getByTestId('email-template-editor-dialog-save-button'))

    await waitFor(() => expect(toast.error).toHaveBeenCalledTimes(1))
    expect(toast.error).toHaveBeenCalledWith(
      'Forbidden: You do not have permission to modify this configuration'
    )
  })

  it('GIVEN a tenant slot WHEN deleting THEN only tenant rows expose delete and the confirm→result state shows the fallback source and subject (US-ET-003)', async () => {
    renderWithProviders(<EmailTemplatesPanel realmId="test-realm" canManage />)

    await screen.findByTestId('email-template-slot-verify_email:zh-CN-delete-button')
    expect(
      screen.queryByTestId('email-template-slot-change_email-delete-button')
    ).not.toBeInTheDocument()

    await user.click(screen.getByTestId('email-template-slot-verify_email:zh-CN-delete-button'))

    vi.mocked(deleteEmailTemplate).mockResolvedValue({
      data: {
        templateType: 'verify_email:zh-CN',
        fallbackSource: 'tenant',
        fallbackContent: {
          subject: 'Subject verify_email',
          text: 'Text verify_email',
          html: '<p>html verify_email</p>',
        },
      },
      error: undefined,
    } as never)
    list = list.filter((slot) => slot.templateType !== 'verify_email:zh-CN')

    await user.click(await screen.findByTestId('email-template-delete-dialog-confirm-button'))

    expect(deleteEmailTemplate).toHaveBeenCalledWith({
      path: { templateType: 'verify_email:zh-CN' },
    })
    expect(
      await screen.findByTestId('email-template-delete-dialog-fallback-source')
    ).toHaveTextContent('Custom')
    expect(screen.getByTestId('email-template-delete-dialog-fallback-subject')).toHaveTextContent(
      'Subject verify_email'
    )
    await waitFor(() => expect(toast.success).toHaveBeenCalledTimes(1))
    await waitFor(() =>
      expect(screen.queryByTestId('email-template-slot-verify_email:zh-CN')).not.toBeInTheDocument()
    )
  })

  it('GIVEN the tenant row was concurrently deleted (DELETE 404) WHEN confirming THEN the delete resolves as success and the fallback reads the refreshed slot (US-ET-003 idempotence)', async () => {
    renderWithProviders(<EmailTemplatesPanel realmId="test-realm" canManage />)

    // The base-slot delete button rendered from the tenant row…
    await screen.findByTestId('email-template-slot-verify_email-delete-button')
    // …then model the concurrent deletion BEFORE confirming: the base slot
    // always exists in the list contract, but its source falls back.
    list = list.map((slot) =>
      slot.templateType === 'verify_email' ? makeEmailTemplateSlot('verify_email', 'builtin') : slot
    )

    vi.mocked(deleteEmailTemplate).mockResolvedValue({
      data: undefined,
      error: { code: 'not_found', message: 'no tenant row' },
      response: { status: 404 },
    } as never)

    await user.click(screen.getByTestId('email-template-slot-verify_email-delete-button'))
    await user.click(await screen.findByTestId('email-template-delete-dialog-confirm-button'))

    await waitFor(() => expect(toast.success).toHaveBeenCalledTimes(1))
    await waitFor(() =>
      expect(screen.getByTestId('email-template-delete-dialog-fallback-source')).toHaveTextContent(
        'Built-in default'
      )
    )
  })

  it('GIVEN a variant row was concurrently deleted (DELETE 404) WHEN confirming THEN the result dialog still states the fallback via the kind base slot (US-ET-003)', async () => {
    renderWithProviders(<EmailTemplatesPanel realmId="test-realm" canManage />)

    await screen.findByTestId('email-template-slot-verify_email:zh-CN-delete-button')
    // Model the concurrent deletion BEFORE confirming: the refreshed list no
    // longer contains the variant row.
    list = list.filter((slot) => slot.templateType !== 'verify_email:zh-CN')

    vi.mocked(deleteEmailTemplate).mockResolvedValue({
      data: undefined,
      error: { code: 'not_found', message: 'no tenant row' },
      response: { status: 404 },
    } as never)

    await user.click(screen.getByTestId('email-template-slot-verify_email:zh-CN-delete-button'))
    await user.click(await screen.findByTestId('email-template-delete-dialog-confirm-button'))

    await waitFor(() => expect(toast.success).toHaveBeenCalledTimes(1))
    await waitFor(() =>
      expect(screen.getByTestId('email-template-delete-dialog-fallback-source')).toHaveTextContent(
        'Custom'
      )
    )
    expect(screen.getByTestId('email-template-delete-dialog-fallback-subject')).toHaveTextContent(
      'Subject verify_email'
    )
  })

  it('GIVEN a save is in flight WHEN pressing Escape THEN the dialog stays open so the pending verdict and draft are not silently lost (US-ET-002)', async () => {
    renderWithProviders(<EmailTemplatesPanel realmId="test-realm" canManage />)

    await user.click(await screen.findByTestId('email-template-slot-login_otp-edit-button'))
    let resolveSave!: (value: unknown) => void
    vi.mocked(upsertEmailTemplate).mockImplementation(
      async () =>
        new Promise((resolve) => {
          resolveSave = resolve
        }) as never
    )

    await user.click(screen.getByTestId('email-template-editor-dialog-save-button'))
    await user.keyboard('{Escape}')

    // The in-flight save owns the dialog: closing now would land the 400 on an
    // unmounted surface (no inline error, no toast) and destroy the draft.
    expect(screen.getByTestId('email-template-editor-dialog-save-button')).toBeInTheDocument()

    resolveSave({
      data: undefined,
      error: { field: 'text', message: 'unknown variable {{unknown}}' },
      response: { status: 400 },
    })
    expect(
      await screen.findByTestId('email-template-editor-dialog-field-error-text')
    ).toHaveTextContent('unknown variable {{unknown}}')
  })

  it('GIVEN an edited draft WHEN previewing THEN the POST body carries the current draft (not the stored value) and renders all three parts (US-ET-004)', async () => {
    renderWithProviders(<EmailTemplatesPanel realmId="test-realm" canManage />)

    await user.click(await screen.findByTestId('email-template-slot-login_otp-edit-button'))
    const subjectInput = (await screen.findByTestId(
      'email-template-editor-dialog-subject-input'
    )) as HTMLInputElement
    await user.clear(subjectInput)
    await user.type(subjectInput, 'Preview draft subject')

    vi.mocked(previewEmailTemplate).mockResolvedValue({
      data: {
        subject: 'Rendered subject',
        text: 'Rendered text',
        html: '<p>Rendered html</p>',
      },
      error: undefined,
    } as never)

    await user.click(screen.getByTestId('email-template-editor-dialog-preview-button'))

    // The preview must reflect what the admin is ABOUT to save — unsaved
    // edits included — or it previews stale content and misleads.
    await waitFor(() => expect(previewEmailTemplate).toHaveBeenCalledTimes(1))
    expect(previewEmailTemplate).toHaveBeenCalledWith({
      body: {
        templateType: 'login_otp',
        content: {
          subject: 'Preview draft subject',
          text: 'Text login_otp',
          html: '<p>html login_otp</p>',
        },
      },
    })
    expect(
      await screen.findByTestId('email-template-editor-dialog-preview-subject')
    ).toHaveTextContent('Rendered subject')
    expect(screen.getByTestId('email-template-editor-dialog-preview-text')).toHaveTextContent(
      'Rendered text'
    )
    expect(screen.getByTestId('email-template-editor-dialog-preview-html')).toHaveAttribute(
      'srcdoc',
      '<p>Rendered html</p>'
    )
  })

  it('GIVEN a 400 preview rejection WHEN previewing THEN the offending field shows a deterministic error instead of a blank render (US-ET-004)', async () => {
    renderWithProviders(<EmailTemplatesPanel realmId="test-realm" canManage />)

    await user.click(await screen.findByTestId('email-template-slot-login_otp-edit-button'))
    vi.mocked(previewEmailTemplate).mockResolvedValue({
      data: undefined,
      error: { field: 'subject', message: 'unknown variable {{x}}' },
      response: { status: 400 },
    } as never)

    await user.click(screen.getByTestId('email-template-editor-dialog-preview-button'))

    // A blank/whitespace render would let the admin believe an invalid template
    // is fine and save a broken one — the rejection must be explicit.
    expect(
      await screen.findByTestId('email-template-editor-dialog-field-error-subject')
    ).toHaveTextContent('unknown variable {{x}}')
    expect(
      screen.queryByTestId('email-template-editor-dialog-preview-section')
    ).not.toBeInTheDocument()
  })

  it('GIVEN canManage=false WHEN rendering THEN write actions are gated off while content stays visible and previewable (US-ET-001)', async () => {
    renderWithProviders(<EmailTemplatesPanel realmId="test-realm" canManage={false} />)

    expect(
      await screen.findByTestId('email-template-slot-verify_email:zh-CN-delete-button')
    ).toBeDisabled()
    expect(screen.getByTestId('email-template-card-verify_email-add-variant-button')).toBeDisabled()
    expect(screen.getByTestId('email-template-slot-verify_email-edit-button')).toHaveTextContent(
      'View'
    )

    await user.click(screen.getByTestId('email-template-slot-verify_email-edit-button'))
    expect(screen.getByText('View email template')).toBeInTheDocument()
    expect(screen.queryByTestId('email-template-editor-dialog-save-button')).not.toBeInTheDocument()
    expect(screen.getByTestId('email-template-editor-dialog-preview-button')).toBeInTheDocument()
    expect(
      (screen.getByTestId('email-template-editor-dialog-subject-input') as HTMLInputElement)
        .disabled
    ).toBe(true)
  })

  it('GIVEN add-language-variant WHEN picking a tag and saving THEN the PUT path is kind:tag seeded from the base slot (variant creation flow)', async () => {
    renderWithProviders(<EmailTemplatesPanel realmId="test-realm" canManage />)

    await user.click(
      await screen.findByTestId('email-template-card-verify_email-add-variant-button')
    )

    expect(
      (
        (await screen.findByTestId(
          'email-template-editor-dialog-subject-input'
        )) as HTMLInputElement
      ).value
    ).toBe('Subject verify_email')

    await user.click(screen.getByTestId('email-template-editor-dialog-locale-select'))
    await user.click(await screen.findByRole('option', { name: 'Custom' }))
    const customInput = (await screen.findByTestId(
      'email-template-editor-dialog-custom-locale-input'
    )) as HTMLInputElement
    await user.type(customInput, 'fr')

    vi.mocked(upsertEmailTemplate).mockResolvedValue({
      data: makeEmailTemplateSlot('verify_email', 'tenant', 'fr'),
      error: undefined,
    } as never)

    await user.click(screen.getByTestId('email-template-editor-dialog-save-button'))

    await waitFor(() => expect(upsertEmailTemplate).toHaveBeenCalledTimes(1))
    expect(upsertEmailTemplate).toHaveBeenCalledWith({
      path: { templateType: 'verify_email:fr' },
      body: {
        subject: 'Subject verify_email',
        text: 'Text verify_email',
        html: '<p>html verify_email</p>',
      },
    })
  })

  it('GIVEN the list query fails WHEN rendering THEN the panel shows its own error with retry (independent of the channel card)', async () => {
    vi.mocked(listEmailTemplates).mockImplementation(
      async () =>
        ({
          data: undefined,
          error: { code: 'internal', message: 'boom' },
          response: { status: 500 },
        }) as never
    )

    renderWithProviders(<EmailTemplatesPanel realmId="test-realm" canManage />)

    expect(await screen.findByTestId('email-templates-error')).toBeInTheDocument()
    expect(screen.getByTestId('email-templates-retry')).toBeInTheDocument()
  })
})
