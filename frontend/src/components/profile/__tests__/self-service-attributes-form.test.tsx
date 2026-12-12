/**
 * @vitest-environment jsdom
 */
import { describe, it, expect, vi, beforeEach } from 'vitest'
import { render, screen, waitFor } from '@testing-library/react'
import { userEvent } from '@testing-library/user-event'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { http, HttpResponse } from 'msw'
import { server } from '@/test/mocks/server'
import { SelfServiceAttributesForm } from '../self-service-attributes-form'

/**
 * FE tests for the profile self-service attributes form (US-UA-005).
 *
 * WHY: the empty-response-renders-nothing rule is the privacy invariant —
 * a non-self-editable attribute must never appear on any user-facing view,
 * and the server filter is the enforcement (the client hiding is the
 * double layer). The change-key payload rule keeps an untouched, never-set
 * required attribute from blocking the save of everything else (DEC-007).
 */

vi.mock('sonner', () => ({
  toast: {
    success: vi.fn(),
    error: vi.fn(),
  },
}))

const BASE = 'http://localhost:3000'

const SELF_ATTRIBUTES = [
  {
    name: 'birthday',
    displayName: 'Birthday',
    valueType: 'string',
    required: false,
    maxLength: null,
    enumOptions: null,
    regex: null,
    multiValue: false,
    selfEditable: true,
    thirdPartyVisible: false,
    values: [],
  },
  {
    name: 'level',
    displayName: 'Level',
    valueType: 'integer',
    required: true,
    maxLength: null,
    enumOptions: null,
    regex: null,
    multiValue: false,
    selfEditable: true,
    thirdPartyVisible: false,
    values: [],
  },
]

function renderForm() {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  })
  return render(
    <QueryClientProvider client={client}>
      <SelfServiceAttributesForm />
    </QueryClientProvider>
  )
}

beforeEach(() => {
  server.use(
    http.get(BASE + '/api/user/profile/attributes', () =>
      HttpResponse.json({ attributes: SELF_ATTRIBUTES })
    )
  )
})

describe('SelfServiceAttributesForm', () => {
  it('renders NOTHING when the realm declares no self-editable attributes', async () => {
    server.use(
      http.get(BASE + '/api/user/profile/attributes', () => HttpResponse.json({ attributes: [] }))
    )
    const { container } = renderForm()
    await waitFor(() => {
      expect(container).toBeEmptyDOMElement()
    })
    expect(screen.queryByTestId('self-service-attributes-section')).not.toBeInTheDocument()
  })

  it('submits only changed keys; an untouched unset required attribute stays out', async () => {
    const user = userEvent.setup()
    let putBody: Record<string, unknown> | undefined
    server.use(
      http.put(BASE + '/api/user/profile/attributes', async ({ request }) => {
        putBody = (await request.json()) as Record<string, unknown>
        // The server echoes the persisted state; the form re-seeds from it.
        return HttpResponse.json({
          attributes: SELF_ATTRIBUTES.map((entry) =>
            entry.name === 'birthday' ? { ...entry, values: ['2000-01-01'] } : entry
          ),
        })
      })
    )

    renderForm()
    await user.type(await screen.findByTestId('my-attribute-birthday-input'), '2000-01-01')
    await user.click(screen.getByTestId('self-service-attributes-save-button'))

    await waitFor(() => {
      expect(putBody).toBeDefined()
    })
    // Only the touched key is in the payload — 'level' (required, never
    // touched, never set) is omitted, so it cannot block this save.
    expect(Object.keys(putBody?.attributes as object)).toEqual(['birthday'])
    expect((putBody?.attributes as Record<string, unknown>).birthday).toBe('2000-01-01')
  })

  it('maps a server 400 onto the field and keeps the entered value editable', async () => {
    const user = userEvent.setup()
    server.use(
      http.put(BASE + '/api/user/profile/attributes', () =>
        HttpResponse.json(
          {
            status: 400,
            code: 'attribute_validation_failed',
            message: 'one or more attribute values failed validation',
            error: 'validation',
            details: {
              errors: [
                {
                  attribute: 'birthday',
                  reason: 'regex_mismatch',
                  message: 'value does not match the declared pattern',
                },
              ],
            },
            requestId: null,
          },
          { status: 400 }
        )
      )
    )

    renderForm()
    await user.type(await screen.findByTestId('my-attribute-birthday-input'), 'not-a-date')
    await user.click(screen.getByTestId('self-service-attributes-save-button'))

    expect(await screen.findByTestId('my-attribute-birthday-error')).toHaveTextContent('pattern')
    // Nothing was persisted (all-or-nothing): the input keeps the value so
    // the user can fix it in place.
    expect(screen.getByTestId('my-attribute-birthday-input')).toHaveValue('not-a-date')
  })
})
