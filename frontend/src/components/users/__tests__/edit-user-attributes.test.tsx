/**
 * @vitest-environment jsdom
 */
import { describe, it, expect, vi, beforeEach } from 'vitest'
import { render, screen, waitFor } from '@testing-library/react'
import { userEvent } from '@testing-library/user-event'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { http, HttpResponse } from 'msw'
import { server } from '@/test/mocks/server'
import { EditUserDialog } from '../edit-user-dialog'
import type { UserResponse } from '@/lib/api-generated'
import { makeUserResponse } from '@/test/fixtures/user'

// US-UA-002: pins the save-order invariant (attributes first; a rejected attribute
// write issues NO base update) and the change-key payload (DEC-007).
vi.mock('sonner', () => ({
  toast: {
    success: vi.fn(),
    error: vi.fn(),
  },
}))

vi.mock('@/stores/auth-store', () => ({
  useRealmId: () => 'test-realm',
}))

const USER: UserResponse = makeUserResponse({
  id: 'user-001',
  email: 'user@test.com',
  // Non-empty nickname keeps the base form valid on submit (updateUserSchema mirror).
  nickname: 'tester',
  realmId: 'test-realm',
  createdAt: '2026-12-01T00:00:00Z',
  phoneMasked: null,
})

const ATTRIBUTES = [
  {
    name: 'plan',
    displayName: 'Plan',
    valueType: 'string',
    required: false,
    maxLength: null,
    enumOptions: ['free', 'pro'],
    regex: null,
    multiValue: false,
    selfEditable: false,
    thirdPartyVisible: false,
    values: [],
  },
  {
    name: 'required_note',
    displayName: 'Note',
    valueType: 'string',
    required: true,
    maxLength: null,
    enumOptions: null,
    regex: null,
    multiValue: false,
    selfEditable: false,
    thirdPartyVisible: false,
    values: [],
  },
]

function renderDialog(props: { canManage?: boolean; status?: UserResponse['status'] }) {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  })
  const view = render(
    <QueryClientProvider client={client}>
      <EditUserDialog
        open
        onOpenChange={() => undefined}
        realmId="test-realm"
        user={props.status ? { ...USER, status: props.status } : USER}
        canManage={props.canManage ?? true}
      />
    </QueryClientProvider>
  )
  return { view, client }
}

const BASE = 'http://localhost:3000'

function makeTracker() {
  const seen: string[] = []
  const track = (method: string) => (path: string) => {
    seen.push(method + ' ' + path)
    return false // not handled — let later handlers respond
  }
  return { seen, track }
}

beforeEach(() => {
  server.use(
    http.get(BASE + '/api/users/user-001/attributes', () =>
      HttpResponse.json({ attributes: ATTRIBUTES })
    )
  )
})

describe('EditUserDialog attribute region', () => {
  it('renders the attribute fields from the value endpoint (embedded definitions)', async () => {
    renderDialog({})
    expect(await screen.findByTestId('user-attributes-section')).toBeInTheDocument()
    expect(screen.getByTestId('user-attribute-plan-select')).toBeInTheDocument()
    expect(screen.getByTestId('user-attribute-required_note-input')).toBeInTheDocument()
    expect(screen.queryByTestId('user-attribute-plan-clear')).not.toBeInTheDocument()
  })

  it('NEVER requests the definitions list endpoint (settings permission decoupling)', async () => {
    const { seen, track } = makeTracker()
    server.events.on('request:start', ({ request }) => {
      seen.push(request.method + ' ' + new URL(request.url).pathname)
    })
    renderDialog({})
    await screen.findByTestId('user-attributes-section')
    await waitFor(() => {
      expect(seen).toContain('GET /api/users/user-001/attributes')
    })
    // Zero requests to the settings.view-gated definition list.
    expect(seen.filter((entry) => entry.includes('/api/user-attributes'))).toEqual([])
    server.events.removeAllListeners()
  })

  it('a rejected attribute write issues NO base-profile update (save order)', async () => {
    const user = userEvent.setup()
    const baseUpdates: string[] = []
    server.use(
      http.put(BASE + '/api/users/user-001/attributes', () =>
        HttpResponse.json(
          {
            status: 400,
            code: 'attribute_validation_failed',
            message: 'one or more attribute values failed validation',
            error: 'validation',
            details: {
              errors: [
                {
                  attribute: 'required_note',
                  reason: 'regex_mismatch',
                  message: 'value does not match the declared pattern',
                },
              ],
            },
            requestId: null,
          },
          { status: 400 }
        )
      ),
      http.put(BASE + '/api/users/user-001', () => {
        baseUpdates.push('called')
        return HttpResponse.json({})
      })
    )

    renderDialog({})
    await user.type(await screen.findByTestId('user-attribute-required_note-input'), 'nope')
    await user.click(screen.getByTestId('user-edit-submit-button'))

    expect(await screen.findByTestId('user-attribute-required_note-error')).toHaveTextContent(
      'pattern'
    )
    // Base update never issued (zero-writes invariant).
    await waitFor(() => {
      expect(baseUpdates).toEqual([])
    })
    expect(screen.getByTestId('user-edit-dialog')).toBeInTheDocument()
  })

  it('attribute 200 + base 500 renders the partial-success banner and keeps the dialog open', async () => {
    const user = userEvent.setup()
    server.use(
      http.put(BASE + '/api/users/user-001/attributes', () =>
        HttpResponse.json({ attributes: ATTRIBUTES })
      ),
      http.put(BASE + '/api/users/user-001', () =>
        HttpResponse.json({ status: 500, code: 'internal_error', message: 'boom' }, { status: 500 })
      )
    )

    renderDialog({})
    await user.type(await screen.findByTestId('user-attribute-required_note-input'), 'ok')
    await user.click(screen.getByTestId('user-edit-submit-button'))

    expect(await screen.findByTestId('user-edit-partial-save-error')).toBeInTheDocument()
    expect(screen.getByTestId('user-edit-dialog')).toBeInTheDocument()
  })

  it('submits only the changed keys (an untouched unset required attribute stays out)', async () => {
    const user = userEvent.setup()
    let attributeBody: Record<string, unknown> | undefined
    let attributeWrites = 0
    let baseUpdates = 0
    server.use(
      http.put(BASE + '/api/users/user-001/attributes', async ({ request }) => {
        attributeWrites += 1
        attributeBody = (await request.json()) as Record<string, unknown>
        return HttpResponse.json({ attributes: ATTRIBUTES })
      }),
      http.put(BASE + '/api/users/user-001', () => {
        baseUpdates += 1
        return HttpResponse.json({})
      })
    )

    renderDialog({})
    await user.type(await screen.findByTestId('user-attribute-required_note-input'), 'hello')
    await user.click(screen.getByTestId('user-edit-submit-button'))

    // Wait for the save to settle (base update runs after the attribute step).
    await waitFor(() => {
      expect(baseUpdates).toBeGreaterThan(0)
    })
    // Exactly one attribute write (a duplicate would double the audit events);
    // untouched, never-set required attribute omitted (DEC-007).
    expect(attributeWrites).toBe(1)
    expect(Object.keys(attributeBody?.attributes as object)).toEqual(['required_note'])
  })

  it('an empty attribute list hides the region entirely', async () => {
    server.use(
      http.get(BASE + '/api/users/user-001/attributes', () => HttpResponse.json({ attributes: [] }))
    )
    renderDialog({})
    await screen.findByTestId('user-edit-dialog')
    await waitFor(() => {
      expect(screen.queryByTestId('user-attributes-section')).not.toBeInTheDocument()
    })
  })

  it('canManage=false renders read-only fields and issues no attribute write on submit', async () => {
    const user = userEvent.setup()
    const attributeWrites: string[] = []
    server.use(
      http.put(BASE + '/api/users/user-001/attributes', () => {
        attributeWrites.push('called')
        return HttpResponse.json({ attributes: ATTRIBUTES })
      }),
      http.put(BASE + '/api/users/user-001', () => HttpResponse.json({}))
    )

    renderDialog({ canManage: false })
    await screen.findByTestId('user-attributes-section')
    expect(screen.getByTestId('user-attribute-required_note-input')).toBeDisabled()
    expect(screen.getByTestId('user-attribute-plan-select')).toBeDisabled()

    await user.click(screen.getByTestId('user-edit-submit-button'))
    await waitFor(() => {
      expect(attributeWrites).toEqual([])
    })
  })

  it('a refetch while open adopts the echo but keeps locally dirty keys', async () => {
    const user = userEvent.setup()
    const { client } = renderDialog({})
    const noteInput = await screen.findByTestId('user-attribute-required_note-input')
    await user.type(noteInput, 'hello')

    // Simulate a concurrent server-side change (or the post-save echo).
    server.use(
      http.get(BASE + '/api/users/user-001/attributes', () =>
        HttpResponse.json({
          attributes: [
            { ...ATTRIBUTES[0], values: ['pro'] },
            { ...ATTRIBUTES[1], values: ['server-value'] },
          ],
        })
      )
    )
    // invalidateQueries refetches the active query immediately (deterministic).
    await client.invalidateQueries({
      queryKey: ['user-attributes', 'test-realm', 'user-001'],
    })
    // Server state adopted (clear affordance appears)…
    await screen.findByTestId('user-attribute-plan-clear')
    // …but the unsaved edit must survive the reseed (an unconditional reset would
    // drop edits typed while a save round-trip was in flight).
    expect(screen.getByTestId('user-attribute-required_note-input')).toHaveValue('hello')
  })

  it('an optional single-value enum attribute can be cleared from the UI', async () => {
    const user = userEvent.setup()
    let attributeBody: Record<string, unknown> | undefined
    server.use(
      http.get(BASE + '/api/users/user-001/attributes', () =>
        HttpResponse.json({
          attributes: [{ ...ATTRIBUTES[0], values: ['pro'] }, ATTRIBUTES[1]],
        })
      ),
      http.put(BASE + '/api/users/user-001/attributes', async ({ request }) => {
        attributeBody = (await request.json()) as Record<string, unknown>
        return HttpResponse.json({ attributes: ATTRIBUTES })
      }),
      http.put(BASE + '/api/users/user-001', () => HttpResponse.json({}))
    )

    renderDialog({})
    const clearButton = await screen.findByTestId('user-attribute-plan-clear')
    await user.click(clearButton)
    await user.click(screen.getByTestId('user-edit-submit-button'))

    await waitFor(() => {
      expect(attributeBody).toBeDefined()
    })
    // The clear submits null (the wire's clear intent, DEC-007).
    expect(Object.keys(attributeBody?.attributes as object)).toEqual(['plan'])
    expect((attributeBody?.attributes as Record<string, unknown>).plan).toBeNull()
  })
})

it.each([
  ['normal', 'Forbidden', 'Disable employee'],
  ['forbidden', 'Normal', 'Restore account'],
] as const)(
  'does not change a %s account before the administrator confirms the impact',
  async (status, option, title) => {
    const user = userEvent.setup()
    const writes = vi.fn()
    const preview = vi.fn()
    server.use(
      http.get(BASE + '/api/users/user-001/attributes', () =>
        HttpResponse.json({ attributes: [] })
      ),
      http.get(BASE + '/api/identity-center/users/user-001/restore-preview', () => {
        preview()
        return HttpResponse.json({
          userId: USER.id,
          email: USER.email,
          requiresConfirmation: true,
          previewVersion: 'v1',
          retainedApps: [],
        })
      }),
      http.put(BASE + '/api/users/user-001', () => {
        writes()
        return HttpResponse.json(USER)
      }),
      http.post(BASE + '/api/identity-center/users/user-001/restore', () => {
        writes()
        return HttpResponse.json({})
      })
    )
    renderDialog({ status })
    await user.click(screen.getByTestId('user-edit-status-select'))
    await user.click(await screen.findByRole('option', { name: option }))
    await user.click(screen.getByTestId('user-edit-submit-button'))
    const dialog = await screen.findByRole('alertdialog', { name: title })
    expect(dialog).toHaveTextContent(USER.email)
    expect(preview).toHaveBeenCalledTimes(status === 'normal' ? 0 : 1)
    await user.click(screen.getByRole('button', { name: 'Cancel' }))
    expect(writes).not.toHaveBeenCalled()
  }
)
