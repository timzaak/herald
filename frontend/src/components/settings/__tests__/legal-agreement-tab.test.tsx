import { describe, it, expect, vi, beforeEach } from 'vitest'
import { screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { http, HttpResponse } from 'msw'
import { server } from '@/test/mocks/server'
import { renderWithProviders } from '@/test/utils/render'
import { LegalAgreementTab } from '../LegalAgreementTab'
import type { AdminAgreementView } from '@/lib/api-generated'

const realmId = 'test-realm'

function makeVersionSummary(overrides?: Record<string, unknown>) {
  return {
    version_id: 'version-001',
    version_no: 1,
    effective_at: '2026-06-30T00:00:00Z',
    source: 'default' as const,
    version_label: null,
    ...overrides,
  }
}

function makeAgreementView(overrides?: Partial<AdminAgreementView>): AdminAgreementView {
  return {
    agreement_type: 'terms_of_service',
    source: 'default',
    current_version: makeVersionSummary({
      agreement_type: 'terms_of_service',
      version_id: 'tos-v1',
      version_no: 1,
    }) as AdminAgreementView['current_version'],
    history: [],
    ...overrides,
  }
}

function setupAdminAgreementsHandler(response: { agreements: AdminAgreementView[] }, status = 200) {
  server.use(
    http.get(`http://localhost:3000/api/legal/admin/agreements`, () =>
      HttpResponse.json(response, { status })
    )
  )
}

// Default draft GET: 404 ("no draft"). The body must mirror the backend ErrorResponse
// (numeric `status`): the query option reads response.error.status — an empty-body 404
// would surface as a query error instead of null.
const draftNotFound = () =>
  new HttpResponse(JSON.stringify({ status: 404, code: 'not_found', message: 'no draft' }), {
    status: 404,
    headers: { 'Content-Type': 'application/json' },
  })
function setupDraftNotFound() {
  server.use(
    http.get(
      `http://localhost:3000/api/legal/admin/agreements/terms_of_service/draft`,
      draftNotFound
    ),
    http.get(`http://localhost:3000/api/legal/admin/agreements/privacy_policy/draft`, draftNotFound)
  )
}

// Fixed version-detail body (the platform-default prefill source); editor tests wait for the prefill or override.
const DEFAULT_TEMPLATE_BODY = '# Platform default template\n\nTemplate body.'
function setupDefaultVersionTemplate(body: string = DEFAULT_TEMPLATE_BODY, onCall?: () => void) {
  server.use(
    http.get(`http://localhost:3000/api/legal/admin/agreements/versions/:versionId`, () => {
      onCall?.()
      return HttpResponse.json({
        agreement_type: 'terms_of_service',
        version_no: 1,
        version_label: null,
        content: { en: body },
        effective_at: '2026-06-29T00:00:00Z',
        mode: 'full_text',
        external_url: null,
      })
    })
  )
}

// Wait for the prefill to land so subsequent typing/clearing is deterministic.
async function waitForPrefill() {
  await waitFor(() => {
    expect(
      (screen.getByTestId('legal-content-en-input-terms_of_service') as HTMLTextAreaElement).value
    ).toBe(DEFAULT_TEMPLATE_BODY)
  })
}

async function clearPrefilledEditor(user: ReturnType<typeof userEvent.setup>) {
  await waitForPrefill()
  await user.clear(screen.getByTestId('legal-content-en-input-terms_of_service'))
}

function setupLegalSettingsHandler(enabled: boolean) {
  server.use(
    http.get(`http://localhost:3000/api/legal/admin/settings`, () => HttpResponse.json({ enabled }))
  )
}

describe('LegalAgreementTab', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    setupDraftNotFound()
    setupDefaultVersionTemplate()
  })

  it('shows loading state while fetching agreements', () => {
    setupAdminAgreementsHandler({ agreements: [] })
    renderWithProviders(<LegalAgreementTab realmId={realmId} canManage={false} />)

    expect(screen.getByTestId('legal-agreements-loading')).toBeInTheDocument()
  })

  it('shows error state and allows retry', async () => {
    setupAdminAgreementsHandler({ agreements: [] }, 500)
    renderWithProviders(<LegalAgreementTab realmId={realmId} canManage={false} />)

    const errorAlert = await screen.findByTestId('legal-agreements-error', {}, { timeout: 3000 })
    expect(errorAlert).toBeInTheDocument()

    const retryButton = screen.getByTestId('legal-agreements-retry')
    expect(retryButton).toBeInTheDocument()
  })

  it('shows empty state when no agreements exist', async () => {
    setupAdminAgreementsHandler({ agreements: [] })
    renderWithProviders(<LegalAgreementTab realmId={realmId} canManage={false} />)

    expect(await screen.findByTestId('legal-agreements-empty')).toBeInTheDocument()
  })

  it('renders view-only notice and hides controls without manage permission', async () => {
    setupAdminAgreementsHandler({
      agreements: [
        makeAgreementView({
          agreement_type: 'terms_of_service',
          source: 'custom',
        }),
        makeAgreementView({
          agreement_type: 'privacy_policy',
          source: 'default',
          current_version: makeVersionSummary({
            agreement_type: 'privacy_policy',
            version_id: 'privacy-v1',
            version_no: 1,
          }) as AdminAgreementView['current_version'],
        }),
      ],
    })

    renderWithProviders(<LegalAgreementTab realmId={realmId} canManage={false} />)

    expect(await screen.findByTestId('legal-agreements-view-only')).toBeInTheDocument()
    expect(screen.getByTestId('legal-agreement-view-only-terms_of_service')).toBeInTheDocument()
    expect(screen.queryByTestId('legal-publish-button-terms_of_service')).not.toBeInTheDocument()
    expect(screen.queryByTestId('legal-revert-button-terms_of_service')).not.toBeInTheDocument()
  })

  it('renders draft + publish + preview controls and hides revert for default source with manage permission', async () => {
    setupAdminAgreementsHandler({
      agreements: [
        makeAgreementView({
          agreement_type: 'terms_of_service',
          source: 'default',
        }),
      ],
    })

    renderWithProviders(<LegalAgreementTab realmId={realmId} canManage />)

    expect(await screen.findByTestId('legal-publish-button-terms_of_service')).toBeInTheDocument()
    expect(screen.getByTestId('legal-save-draft-button-terms_of_service')).toBeInTheDocument()
    expect(screen.getByTestId('legal-preview-button-terms_of_service')).toBeInTheDocument()
    expect(screen.queryByTestId('legal-revert-button-terms_of_service')).not.toBeInTheDocument()
    expect(screen.getByTestId('legal-history-empty-terms_of_service')).toBeInTheDocument()
  })

  // 开关必须反映后端存储值（漂移会让管理员误判合规状态）；settings 落值前按 fail-open 渲染。
  it('renders the consent switch mirroring the stored realm setting', async () => {
    setupAdminAgreementsHandler({
      agreements: [makeAgreementView({ agreement_type: 'terms_of_service', source: 'custom' })],
    })
    setupLegalSettingsHandler(false)

    renderWithProviders(<LegalAgreementTab realmId={realmId} canManage />)

    await waitFor(() => {
      expect(screen.getByTestId('legal-consent-switch')).toHaveAttribute('data-state', 'unchecked')
    })
    expect(screen.getByTestId('legal-consent-switch-off-notice')).toBeInTheDocument()
  })

  // 后端缺失行 fail-open：无配置时 UI 不得显示关闭态。
  it('defaults the consent switch to enabled while settings load or on failure', async () => {
    setupAdminAgreementsHandler({
      agreements: [makeAgreementView({ agreement_type: 'terms_of_service', source: 'custom' })],
    })
    server.use(
      http.get(
        `http://localhost:3000/api/legal/admin/settings`,
        () => new HttpResponse(null, { status: 500 })
      )
    )

    renderWithProviders(<LegalAgreementTab realmId={realmId} canManage />)

    const switchEl = await screen.findByTestId('legal-consent-switch')
    expect(switchEl).toHaveAttribute('data-state', 'checked')
    expect(screen.queryByTestId('legal-consent-switch-off-notice')).not.toBeInTheDocument()
    // Fail-open ≠ 静默：读取失败必须可见（错误在重试耗尽后才落定，需等待）。
    await waitFor(
      () => expect(screen.getByTestId('legal-consent-switch-load-error')).toBeInTheDocument(),
      { timeout: 5000 }
    )
  })

  // 确认后即落库：开关一次翻转就改变全租户所有注册/登录入口，必须经确认才生效。
  it('PUTs the next switch state after the confirmation step when toggled with manage permission', async () => {
    setupAdminAgreementsHandler({
      agreements: [makeAgreementView({ agreement_type: 'terms_of_service', source: 'custom' })],
    })
    setupLegalSettingsHandler(true)
    const putBodies: boolean[] = []
    server.use(
      http.put(`http://localhost:3000/api/legal/admin/settings`, async ({ request }) => {
        const body = (await request.json()) as { enabled: boolean }
        putBodies.push(body.enabled)
        return HttpResponse.json({
          message: 'Legal consent settings updated',
          enabled: body.enabled,
          updated_at: '2026-12-23T00:00:00Z',
        })
      })
    )

    renderWithProviders(<LegalAgreementTab realmId={realmId} canManage />)

    const user = userEvent.setup()
    const switchEl = await screen.findByTestId('legal-consent-switch')
    await user.click(switchEl)

    expect(putBodies).toEqual([])
    await user.click(await screen.findByTestId('legal-consent-confirm-apply'))

    await waitFor(() => {
      expect(putBodies).toEqual([false])
    })
  })

  it('renders version history entries with source badges', async () => {
    setupAdminAgreementsHandler({
      agreements: [
        makeAgreementView({
          agreement_type: 'terms_of_service',
          source: 'custom',
          history: [
            makeVersionSummary({
              version_id: 'tos-v1',
              version_no: 1,
              source: 'default',
            }),
            makeVersionSummary({
              version_id: 'tos-v2',
              version_no: 2,
              source: 'custom',
              version_label: 'June update',
            }),
          ],
        }),
      ],
    })

    renderWithProviders(<LegalAgreementTab realmId={realmId} canManage={false} />)

    await screen.findByTestId('legal-history-table-terms_of_service')
    expect(screen.getByTestId('legal-history-row-terms_of_service-tos-v1')).toBeInTheDocument()
    expect(screen.getByTestId('legal-history-row-terms_of_service-tos-v2')).toBeInTheDocument()
    expect(screen.getAllByTestId('source-badge-default')).toHaveLength(1)
    expect(screen.getAllByTestId('source-badge-custom')).toHaveLength(2)
  })

  it('validates that at least one locale content is provided before publishing', async () => {
    setupAdminAgreementsHandler({
      agreements: [makeAgreementView()],
    })

    renderWithProviders(<LegalAgreementTab realmId={realmId} canManage />)
    const user = userEvent.setup()

    const publishButton = await screen.findByTestId('legal-publish-button-terms_of_service')
    await clearPrefilledEditor(user)
    await user.click(publishButton)

    expect(await screen.findByText(/English content is required/i)).toBeInTheDocument()
  })

  it('publishes from a draft: saves draft then publishes, invalidating the admin agreements query', async () => {
    let listCalls = 0
    let saveDraftBody: unknown
    let publishBody: unknown
    let publishCalls = 0

    server.use(
      http.get(`http://localhost:3000/api/legal/admin/agreements`, () => {
        listCalls += 1
        return HttpResponse.json({
          agreements: [
            makeAgreementView({
              agreement_type: 'terms_of_service',
              source: 'default',
            }),
          ],
        })
      }),
      http.put(
        `http://localhost:3000/api/legal/admin/agreements/terms_of_service/draft`,
        async ({ request }) => {
          saveDraftBody = await request.json()
          return HttpResponse.json({
            agreement_type: 'terms_of_service',
            content: { en: 'Updated terms' },
            version_label: 'Summer update',
            updated_at: '2026-07-01T00:00:00Z',
          })
        }
      ),
      http.post(
        `http://localhost:3000/api/legal/admin/agreements/terms_of_service/publish`,
        async ({ request }) => {
          publishCalls += 1
          publishBody = await request.json().catch(() => null)
          return HttpResponse.json({
            version_id: 'tos-v2',
            version_no: 2,
            effective_at: '2026-07-01T00:00:00Z',
          })
        }
      )
    )

    renderWithProviders(<LegalAgreementTab realmId={realmId} canManage />)
    const user = userEvent.setup()

    await screen.findByTestId('legal-publish-button-terms_of_service')
    await clearPrefilledEditor(user)

    await user.type(
      screen.getByTestId('legal-version-label-input-terms_of_service'),
      'Summer update'
    )
    await user.type(screen.getByTestId('legal-content-en-input-terms_of_service'), 'Updated terms')
    await user.click(screen.getByTestId('legal-publish-button-terms_of_service'))
    // UX-07: publishing now confirms first — the button only opens the dialog.
    await user.click(await screen.findByTestId('legal-publish-confirm-terms_of_service'))

    await waitFor(() => {
      expect(saveDraftBody).toEqual({
        content: { en: 'Updated terms' },
        version_label: 'Summer update',
        mode: 'full_text',
        external_url: null,
      })
    })
    await waitFor(() => {
      expect(publishCalls).toBe(1)
    })
    expect(publishBody).toEqual({ version_label: 'Summer update' })

    await waitFor(() => {
      expect(listCalls).toBeGreaterThanOrEqual(2)
    })
  })

  it('saves a draft without publishing when Save Draft is clicked', async () => {
    let saveDraftBody: unknown
    let saveCalls = 0
    let publishCalls = 0

    server.use(
      http.get(`http://localhost:3000/api/legal/admin/agreements`, () =>
        HttpResponse.json({
          agreements: [makeAgreementView({ source: 'default' })],
        })
      ),
      http.put(
        `http://localhost:3000/api/legal/admin/agreements/terms_of_service/draft`,
        async ({ request }) => {
          saveCalls += 1
          saveDraftBody = await request.json()
          return HttpResponse.json({
            agreement_type: 'terms_of_service',
            content: { en: 'work in progress' },
            version_label: 'wip',
            updated_at: '2026-07-01T00:00:00Z',
          })
        }
      ),
      http.post(`http://localhost:3000/api/legal/admin/agreements/terms_of_service/publish`, () => {
        publishCalls += 1
        return HttpResponse.json({
          version_id: 'tos-v2',
          version_no: 2,
          effective_at: '2026-07-01T00:00:00Z',
        })
      })
    )

    renderWithProviders(<LegalAgreementTab realmId={realmId} canManage />)
    const user = userEvent.setup()

    await screen.findByTestId('legal-save-draft-button-terms_of_service')
    await clearPrefilledEditor(user)
    await user.type(
      screen.getByTestId('legal-content-en-input-terms_of_service'),
      'work in progress'
    )
    await user.type(screen.getByTestId('legal-version-label-input-terms_of_service'), 'wip')
    await user.click(screen.getByTestId('legal-save-draft-button-terms_of_service'))

    await waitFor(() => {
      expect(saveCalls).toBe(1)
    })
    expect(saveDraftBody).toEqual({
      content: { en: 'work in progress' },
      version_label: 'wip',
      mode: 'full_text',
      external_url: null,
    })
    expect(publishCalls).toBe(0)
  })

  it('opens a Markdown preview dialog rendering the current content', async () => {
    setupAdminAgreementsHandler({
      agreements: [makeAgreementView({ source: 'default' })],
    })

    renderWithProviders(<LegalAgreementTab realmId={realmId} canManage />)
    const user = userEvent.setup()

    await screen.findByTestId('legal-preview-button-terms_of_service')
    await clearPrefilledEditor(user)
    await user.type(
      screen.getByTestId('legal-content-en-input-terms_of_service'),
      '# Heading{enter}{enter}**bold** text'
    )
    await user.click(screen.getByTestId('legal-preview-button-terms_of_service'))

    const dialog = await screen.findByTestId('legal-preview-dialog-terms_of_service')
    expect(dialog).toBeInTheDocument()
    expect(dialog.querySelector('h1')).not.toBeNull()
    expect(dialog.querySelector('strong')).not.toBeNull()
  })

  it('seeds the edit form from an existing draft', async () => {
    setupAdminAgreementsHandler({
      agreements: [makeAgreementView({ source: 'default' })],
    })
    server.use(
      http.get(`http://localhost:3000/api/legal/admin/agreements/terms_of_service/draft`, () =>
        HttpResponse.json({
          agreement_type: 'terms_of_service',
          content: { en: 'resumed draft body' },
          version_label: 'resumed label',
          updated_at: '2026-07-01T00:00:00Z',
        })
      )
    )

    renderWithProviders(<LegalAgreementTab realmId={realmId} canManage />)

    // Discard button renders only when a draft is present (doubles as load gate).
    await screen.findByTestId('legal-discard-draft-button-terms_of_service')
    expect(
      (screen.getByTestId('legal-version-label-input-terms_of_service') as HTMLInputElement).value
    ).toBe('resumed label')
    expect(
      (screen.getByTestId('legal-content-en-input-terms_of_service') as HTMLTextAreaElement).value
    ).toBe('resumed draft body')
  })

  it('does not reset the mode select when a staged draft resolves after the admin edits the form', async () => {
    // Regression: the seed effect re-ran on every React Query draft reference change and
    // clobbered a manual mode switch made before a staged draft resolved. Reproduced by
    // holding the draft GET pending until after the admin picks link.
    let resolveDraft!: () => void
    const draftGate = new Promise<void>((resolve) => {
      resolveDraft = resolve
    })
    setupAdminAgreementsHandler({
      agreements: [makeAgreementView({ source: 'default' })],
    })
    server.use(
      http.get(
        `http://localhost:3000/api/legal/admin/agreements/terms_of_service/draft`,
        async () => {
          await draftGate
          return HttpResponse.json({
            agreement_type: 'terms_of_service',
            content: { en: 'leftover draft body' },
            version_label: 'leftover',
            updated_at: '2026-07-01T00:00:00Z',
            mode: 'full_text',
            pending_version_no: 2,
          })
        }
      )
    )

    renderWithProviders(<LegalAgreementTab realmId={realmId} canManage />)
    const user = userEvent.setup()

    const card = await screen.findByTestId('legal-agreement-card-terms_of_service')
    await user.selectOptions(within(card).getByTestId('legal-mode-select-terms_of_service'), 'link')
    await screen.findByTestId('legal-external-url-input-terms_of_service')

    // Let React flush the post-resolution reseed before asserting.
    resolveDraft()
    await new Promise((resolve) => setTimeout(resolve, 300))

    expect(
      (screen.getByTestId('legal-mode-select-terms_of_service') as HTMLSelectElement).value
    ).toBe('link')
    expect(screen.getByTestId('legal-external-url-input-terms_of_service')).toBeInTheDocument()
  })

  it('discards a draft after confirmation', async () => {
    let discardCalled = false

    server.use(
      http.get(`http://localhost:3000/api/legal/admin/agreements`, () =>
        HttpResponse.json({
          agreements: [makeAgreementView({ source: 'default' })],
        })
      ),
      http.get(`http://localhost:3000/api/legal/admin/agreements/terms_of_service/draft`, () =>
        HttpResponse.json({
          agreement_type: 'terms_of_service',
          content: { en: 'doomed draft' },
          version_label: null,
          updated_at: '2026-07-01T00:00:00Z',
        })
      ),
      http.delete(`http://localhost:3000/api/legal/admin/agreements/terms_of_service/draft`, () => {
        discardCalled = true
        return new HttpResponse(null, { status: 204 })
      })
    )

    renderWithProviders(<LegalAgreementTab realmId={realmId} canManage />)
    const user = userEvent.setup()

    await screen.findByTestId('legal-discard-draft-button-terms_of_service')
    await user.click(screen.getByTestId('legal-discard-draft-button-terms_of_service'))

    expect(
      await screen.findByTestId('legal-discard-draft-dialog-title-terms_of_service')
    ).toBeInTheDocument()
    await user.click(screen.getByTestId('legal-discard-draft-confirm-terms_of_service'))

    await waitFor(() => {
      expect(discardCalled).toBe(true)
    })
  })

  it('reverts a custom agreement to platform default after confirmation', async () => {
    let listCalls = 0
    let revertCalled = false

    server.use(
      http.get(`http://localhost:3000/api/legal/admin/agreements`, () => {
        listCalls += 1
        return HttpResponse.json({
          agreements: [
            makeAgreementView({
              agreement_type: 'terms_of_service',
              source: 'custom',
            }),
          ],
        })
      }),
      http.delete(
        `http://localhost:3000/api/legal/admin/agreements/terms_of_service/custom`,
        () => {
          revertCalled = true
          return HttpResponse.json({
            version_id: 'tos-v3',
            version_no: 3,
            effective_at: '2026-07-02T00:00:00Z',
          })
        }
      )
    )

    renderWithProviders(<LegalAgreementTab realmId={realmId} canManage />)
    const user = userEvent.setup()

    await screen.findByTestId('legal-revert-button-terms_of_service')
    await user.click(screen.getByTestId('legal-revert-button-terms_of_service'))

    expect(
      await screen.findByTestId('legal-revert-dialog-title-terms_of_service')
    ).toBeInTheDocument()

    await user.click(screen.getByTestId('legal-revert-confirm-terms_of_service'))

    await waitFor(() => {
      expect(revertCalled).toBe(true)
    })

    await waitFor(() => {
      expect(listCalls).toBeGreaterThanOrEqual(2)
    })
  })

  it('disables the preview button when the content textarea is empty', async () => {
    setupAdminAgreementsHandler({
      agreements: [makeAgreementView({ source: 'default' })],
    })

    renderWithProviders(<LegalAgreementTab realmId={realmId} canManage />)

    const previewButton = await screen.findByTestId('legal-preview-button-terms_of_service')
    const user = userEvent.setup()
    await clearPrefilledEditor(user)
    expect(previewButton).toBeDisabled()
  })

  it('opens a version detail dialog with the past body when a history row View is clicked', async () => {
    let versionCalls = 0

    setupAdminAgreementsHandler({
      agreements: [
        makeAgreementView({
          agreement_type: 'terms_of_service',
          source: 'custom',
          history: [
            makeVersionSummary({
              version_id: 'tos-v1',
              version_no: 1,
              source: 'default',
            }),
          ],
        }),
      ],
    })
    server.use(
      http.get(`http://localhost:3000/api/legal/admin/agreements/versions/tos-v1`, () => {
        versionCalls += 1
        return HttpResponse.json({
          agreement_type: 'terms_of_service',
          version_no: 1,
          version_label: null,
          content: { en: '# Old heading{enter}{enter}legacy body' },
          effective_at: '2026-06-30T00:00:00Z',
        })
      })
    )

    renderWithProviders(<LegalAgreementTab realmId={realmId} canManage={false} />)
    const user = userEvent.setup()

    await screen.findByTestId('legal-history-row-terms_of_service-tos-v1')
    await user.click(screen.getByTestId('legal-history-view-button-terms_of_service-tos-v1'))

    const dialog = await screen.findByTestId('legal-version-dialog-terms_of_service')
    expect(dialog).toBeInTheDocument()
    await waitFor(() => {
      expect(dialog.querySelector('h1')).not.toBeNull()
    })
    expect(versionCalls).toBe(1)
  })

  it('prefills the editor with the platform default template on a default-source realm', async () => {
    setupAdminAgreementsHandler({
      agreements: [makeAgreementView({ source: 'default' })],
    })

    renderWithProviders(<LegalAgreementTab realmId={realmId} canManage />)

    // New realm rides the platform default; the editor opens with the template (tweak, not rewrite).
    await waitForPrefill()
    expect(
      (screen.getByTestId('legal-version-label-input-terms_of_service') as HTMLInputElement).value
    ).toBe('')
    expect(screen.getByTestId('legal-default-prefill-hint-terms_of_service')).toBeInTheDocument()
  })

  it('does not prefill the editor or show the hint on a custom-source realm', async () => {
    let versionCalls = 0
    setupDefaultVersionTemplate(DEFAULT_TEMPLATE_BODY, () => {
      versionCalls += 1
    })
    setupAdminAgreementsHandler({
      agreements: [makeAgreementView({ source: 'custom' })],
    })

    renderWithProviders(<LegalAgreementTab realmId={realmId} canManage />)

    await screen.findByTestId('legal-agreement-card-terms_of_service')
    // Custom realms start blank on purpose (publish mints an immutable version + reconsent);
    // wait out any buggy prefill fetch before asserting absence.
    await new Promise((resolve) => setTimeout(resolve, 200))
    expect(
      (screen.getByTestId('legal-content-en-input-terms_of_service') as HTMLTextAreaElement).value
    ).toBe('')
    expect(versionCalls).toBe(0)
    expect(
      screen.queryByTestId('legal-default-prefill-hint-terms_of_service')
    ).not.toBeInTheDocument()
  })

  it('keeps the editor blank after publishing instead of reseeding the platform template', async () => {
    // Regression: draft-null resolution can land while source still reads the stale 'default';
    // prefill must stay suppressed after publish or the editor refills with the platform template.
    let publishCalls = 0
    server.use(
      http.put(`http://localhost:3000/api/legal/admin/agreements/terms_of_service/draft`, () =>
        HttpResponse.json({
          agreement_type: 'terms_of_service',
          content: { en: DEFAULT_TEMPLATE_BODY },
          version_label: null,
          updated_at: '2026-07-01T00:00:00Z',
        })
      ),
      http.post(`http://localhost:3000/api/legal/admin/agreements/terms_of_service/publish`, () => {
        publishCalls += 1
        return HttpResponse.json({
          version_id: 'tos-v2',
          version_no: 2,
          effective_at: '2026-07-01T00:00:00Z',
        })
      })
    )
    setupAdminAgreementsHandler({
      agreements: [makeAgreementView({ source: 'default' })],
    })

    renderWithProviders(<LegalAgreementTab realmId={realmId} canManage />)
    const user = userEvent.setup()

    await waitForPrefill()
    await user.click(screen.getByTestId('legal-publish-button-terms_of_service'))
    await user.click(await screen.findByTestId('legal-publish-confirm-terms_of_service'))
    await waitFor(() => {
      expect(publishCalls).toBe(1)
    })

    await new Promise((resolve) => setTimeout(resolve, 300))
    expect(
      (screen.getByTestId('legal-content-en-input-terms_of_service') as HTMLTextAreaElement).value
    ).toBe('')
  })
})
