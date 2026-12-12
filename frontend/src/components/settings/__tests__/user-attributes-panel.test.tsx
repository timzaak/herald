/**
 * @vitest-environment jsdom
 */
import { describe, it, expect, vi, beforeEach } from 'vitest'
import { render, screen, waitFor } from '@testing-library/react'
import { userEvent } from '@testing-library/user-event'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { http, HttpResponse } from 'msw'
import { server } from '@/test/mocks/server'
import { UserAttributesPanel } from '../user-attributes-panel'

/**
 * FE tests for the Settings "User Attributes" panel (US-UA-001).
 *
 * WHY: the panel is the declaration management face — the write-entry
 * permission gate (settings.manage) and the 409 conflict presentation are
 * the two UI contracts the story pins. A write button enabled without the
 * permission is a guaranteed-403 broken entry; a conflict without its
 * count/samples leaves the admin unable to decide (widen vs fix values).
 */

vi.mock('sonner', () => ({
  toast: {
    success: vi.fn(),
    error: vi.fn(),
  },
}))

const DEFINITIONS = [
  {
    name: 'plan',
    displayName: 'Plan',
    valueType: 'string',
    required: true,
    maxLength: null,
    enumOptions: ['free', 'pro'],
    regex: null,
    multiValue: false,
    selfEditable: false,
    thirdPartyVisible: false,
    createdAt: '2026-12-01T00:00:00Z',
    updatedAt: '2026-12-01T00:00:00Z',
  },
  {
    name: 'tags',
    displayName: 'Tags',
    valueType: 'string',
    required: false,
    maxLength: null,
    enumOptions: null,
    regex: null,
    multiValue: true,
    selfEditable: false,
    thirdPartyVisible: false,
    createdAt: '2026-12-02T00:00:00Z',
    updatedAt: '2026-12-02T00:00:00Z',
  },
]

function renderPanel(canManage: boolean) {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  })
  return render(
    <QueryClientProvider client={client}>
      <UserAttributesPanel realmId="test-realm" canManage={canManage} />
    </QueryClientProvider>
  )
}

beforeEach(() => {
  server.use(
    http.get('/api/user-attributes', () => HttpResponse.json({ definitions: DEFINITIONS }))
  )
})

describe('UserAttributesPanel', () => {
  it('renders the definitions list from the query (creation order)', async () => {
    renderPanel(true)
    expect(await screen.findByTestId('attribute-row-plan')).toBeInTheDocument()
    expect(screen.getByTestId('attribute-row-tags')).toBeInTheDocument()
    expect(screen.getByTestId('user-attributes-panel')).toBeInTheDocument()
  })

  it('disables every write entry without settings.manage', async () => {
    renderPanel(false)
    await screen.findByTestId('attribute-row-plan')
    expect(screen.getByTestId('create-attribute-button')).toBeDisabled()
    expect(screen.getByTestId('attribute-row-plan-edit-button')).toBeDisabled()
    expect(screen.getByTestId('attribute-row-plan-delete-button')).toBeDisabled()
  })

  it('enables the write entries with settings.manage', async () => {
    renderPanel(true)
    await screen.findByTestId('attribute-row-plan')
    expect(screen.getByTestId('create-attribute-button')).toBeEnabled()
    expect(screen.getByTestId('attribute-row-plan-edit-button')).toBeEnabled()
    expect(screen.getByTestId('attribute-row-plan-delete-button')).toBeEnabled()
  })

  it('renders the 409 conflict count and samples inside the dialog', async () => {
    const user = userEvent.setup()
    server.use(
      http.post('/api/user-attributes', () =>
        HttpResponse.json(
          {
            status: 409,
            code: 'attribute_conflict',
            message:
              "2 user(s) have stored values that conflict with the new validation rules for attribute 'plan'",
            error: 'conflict',
            details: {
              attribute: 'plan',
              conflictingUsers: 2,
              samples: [
                { userId: 'user-001', values: ['enterprise'] },
                { userId: 'user-002', values: ['legacy'] },
              ],
            },
            requestId: null,
          },
          { status: 409 }
        )
      )
    )

    renderPanel(true)
    await user.click(await screen.findByTestId('create-attribute-button'))
    await user.type(await screen.findByTestId('attribute-name-input'), 'plan')
    await user.type(screen.getByTestId('attribute-display-name-input'), 'Plan')
    await user.click(screen.getByTestId('attribute-definition-submit-button'))

    // The dialog stays open and renders the count + samples; the admin can
    // decide (widen rules or fix the stored values first).
    expect(await screen.findByTestId('attribute-conflict-count')).toHaveTextContent('2')
    const samples = await screen.findByTestId('attribute-conflict-samples')
    expect(samples).toHaveTextContent('user-001')
    expect(samples).toHaveTextContent('enterprise')
    expect(screen.getByTestId('attribute-definition-dialog')).toBeInTheDocument()
  })
})
