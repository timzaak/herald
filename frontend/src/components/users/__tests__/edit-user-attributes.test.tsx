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

/**
 * FE tests for the edit dialog's attribute region (US-UA-002).
 *
 * WHY: the save-order invariant — "attributes first, base profile second;
 * a rejected attribute write issues NO base update" — is the dialog's core
 * promise (zero-writes on validation failure). A partial write here would
 * persist data the admin believed was rejected. Also pinned: the dialog
 * never calls the settings.view-gated definitions endpoint (a delegated
 * admin with users.manage but no settings.view must still get the region),
 * the change-key payload (untouched keys are omitted), and the read-only
 * render without users.manage.
 */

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
  // A non-empty nickname keeps the base form valid on submit (the
  // updateUserSchema mirror rejects empty strings).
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

function renderDialog(props: { canManage?: boolean }) {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  })
  const view = render(
    <QueryClientProvider client={client}>
      <EditUserDialog
        open
        onOpenChange={() => undefined}
        realmId="test-realm"
        user={USER}
        canManage={props.canManage ?? true}
      />
    </QueryClientProvider>
  )
  return { view, client }
}

const BASE = 'http://localhost:3000'

/** Track every request the dialog issues, keyed by method+path. */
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
    // Enum attribute renders a select; the plain text attribute an input.
    expect(screen.getByTestId('user-attribute-plan-select')).toBeInTheDocument()
    expect(screen.getByTestId('user-attribute-required_note-input')).toBeInTheDocument()
    // No value yet → no clear affordance on the optional enum select.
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
    // The dialog renders the region purely from the value endpoint —
    // zero requests to the settings.view-gated definition list.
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

    // The field-level message lands next to the attribute…
    expect(await screen.findByTestId('user-attribute-required_note-error')).toHaveTextContent(
      'pattern'
    )
    // …and the base update was never issued (zero-writes invariant).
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

    // Wait for the save to fully settle (base update runs after the
    // attribute step) before counting.
    await waitFor(() => {
      expect(baseUpdates).toBeGreaterThan(0)
    })
    // One save is exactly one attribute write — a duplicated write would
    // re-send the merge payload and double the audit events.
    expect(attributeWrites).toBe(1)
    // The touched key is the ONLY attribute key in the payload — the
    // untouched, never-set required attribute is omitted (DEC-007: no user
    // is forced to fill a required attribute to save anything else).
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

    // Concurrent server-side change (or the post-save echo): the next fetch
    // returns different values for both attributes.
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
    // Deterministic refetch (focus refetch would respect the staleTime
    // window); invalidateQueries refetches the active query immediately.
    await client.invalidateQueries({
      queryKey: ['user-attributes', 'test-realm', 'user-001'],
    })
    // The echo's plan value lands (clear affordance appears on the
    // untouched optional enum attribute — the server state was adopted).
    await screen.findByTestId('user-attribute-plan-clear')
    // The unsaved edit must survive the reseed — an unconditional reset
    // here silently dropped edits typed while a save round-trip was in
    // flight (and cleared the partial-save banner with them).
    expect(screen.getByTestId('user-attribute-required_note-input')).toHaveValue('hello')
  })

  it('an optional single-value enum attribute can be cleared from the UI', async () => {
    const user = userEvent.setup()
    let attributeBody: Record<string, unknown> | undefined
    server.use(
      // The echo holds a value for the optional enum attribute.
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
    // The clear submits null (the wire's clear intent) for the touched key
    // — the server contract allows it for non-required attributes
    // (DEC-007), and the UI must be able to express it.
    expect(Object.keys(attributeBody?.attributes as object)).toEqual(['plan'])
    expect((attributeBody?.attributes as Record<string, unknown>).plan).toBeNull()
  })
})
