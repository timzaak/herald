/**
 * @vitest-environment jsdom
 */
import { describe, it, expect, vi, beforeEach } from 'vitest'
import { screen, waitFor } from '@testing-library/react'
import { userEvent } from '@testing-library/user-event'
import { QueryClient } from '@tanstack/react-query'
import { http, HttpResponse } from 'msw'
import { toast } from 'sonner'
import { server } from '@/test/mocks/server'
import { renderWithProviders } from '@/test/utils/render'
import { ExternalMcpResourcesTab } from '../external-mcp-resources-tab'

// US-MSA-001/002: each test pins a contract whose loss would widen the tenant's authorization blast radius.
vi.mock('sonner', () => ({
  toast: {
    success: vi.fn(),
    error: vi.fn(),
  },
}))

const ITEM = {
  id: 'res-001',
  realmId: 'test-realm',
  resourceUri: 'https://mcp.example.com',
  displayName: 'Example MCP',
  scopes: ['notes:read'],
  enabled: true,
  generation: 0,
  createdAt: '2026-12-01T00:00:00Z',
  updatedAt: '2026-12-01T00:00:00Z',
}

const EMPTY_ITEM = {
  ...ITEM,
  id: 'res-002',
  resourceUri: 'https://empty.example.com',
  displayName: 'Empty Scopes',
  scopes: [],
  enabled: false,
}

function renderTab(canManage: boolean) {
  const client = new QueryClient({
    defaultOptions: {
      // refetchOnWindowFocus off: userEvent focus events would inject background refetches.
      queries: { retry: false, refetchOnWindowFocus: false },
      mutations: { retry: false },
    },
  })
  return renderWithProviders(
    <ExternalMcpResourcesTab realmId="test-realm" canManage={canManage} />,
    client
  )
}

beforeEach(() => {
  server.use(http.get('/api/mcp-resources', () => HttpResponse.json({ items: [ITEM, EMPTY_ITEM] })))
})

describe('ExternalMcpResourcesTab', () => {
  it('renders the whitelist rows with scope counts (empty scopes = strictest)', async () => {
    renderTab(true)
    expect(await screen.findByTestId('external-mcp-row-res-001-display-name')).toHaveTextContent(
      'Example MCP'
    )
    expect(screen.getAllByTestId('external-mcp-row-scope-count')[0]).toHaveTextContent('Scopes: 1')
    expect(screen.getAllByTestId('external-mcp-row-scope-count')[1]).toHaveTextContent('Scopes: 0')
  })

  it('creates an entry: https URI + name submit a POST with the typed body; dialog closes and the list refetches', async () => {
    const user = userEvent.setup()
    const posts: Array<Record<string, unknown>> = []
    server.use(
      http.post('/api/mcp-resources', async ({ request }) => {
        posts.push((await request.json()) as Record<string, unknown>)
        return HttpResponse.json(
          { ...ITEM, id: 'res-new', resourceUri: 'https://new.example.com' },
          { status: 201 }
        )
      })
    )

    renderTab(true)
    await user.click(await screen.findByTestId('create-external-mcp-resource-button'))
    await user.type(await screen.findByTestId('external-mcp-uri-input'), 'https://new.example.com')
    await user.type(screen.getByTestId('external-mcp-display-name-input'), 'New MCP')
    await user.click(screen.getByTestId('external-mcp-submit-button'))

    await waitFor(() => expect(posts).toHaveLength(1))
    // Empty scopes submittable by design (strictest authorization); enabled defaults on.
    expect(posts[0]).toEqual({
      resourceUri: 'https://new.example.com',
      displayName: 'New MCP',
      scopes: [],
      enabled: true,
    })
    await waitFor(() =>
      expect(screen.queryByTestId('external-mcp-resource-dialog')).not.toBeInTheDocument()
    )
  })

  it('rejects a non-https URI at the field with no POST issued', async () => {
    const user = userEvent.setup()
    const posts: unknown[] = []
    server.use(
      http.post('/api/mcp-resources', async ({ request }) => {
        posts.push(await request.json())
        return HttpResponse.json(ITEM, { status: 201 })
      })
    )

    renderTab(true)
    await user.click(await screen.findByTestId('create-external-mcp-resource-button'))
    await user.type(
      await screen.findByTestId('external-mcp-uri-input'),
      'http://insecure.example.com'
    )
    await user.type(screen.getByTestId('external-mcp-display-name-input'), 'Insecure')
    await user.click(screen.getByTestId('external-mcp-submit-button'))

    // The mirror must block in-browser: no request may leak (the server would 400 anyway).
    expect(await screen.findByRole('alert')).toHaveTextContent(/https/i)
    expect(posts).toHaveLength(0)
    expect(screen.getByTestId('external-mcp-resource-dialog')).toBeInTheDocument()
  })

  it('pre-checks tenant-uniqueness against the loaded list (duplicate = field error, no POST)', async () => {
    const user = userEvent.setup()
    const posts: unknown[] = []
    server.use(
      http.post('/api/mcp-resources', async ({ request }) => {
        posts.push(await request.json())
        return HttpResponse.json(ITEM, { status: 201 })
      })
    )

    renderTab(true)
    await user.click(await screen.findByTestId('create-external-mcp-resource-button'))
    await user.type(await screen.findByTestId('external-mcp-uri-input'), ITEM.resourceUri)
    await user.type(screen.getByTestId('external-mcp-display-name-input'), 'Duplicate')
    await user.click(screen.getByTestId('external-mcp-submit-button'))

    expect(await screen.findByRole('alert')).toHaveTextContent(/already registered/i)
    expect(posts).toHaveLength(0)
  })

  it('routes the server 400 to the same field error (pre-check can be concurrently stale)', async () => {
    const user = userEvent.setup()
    server.use(
      http.post('/api/mcp-resources', () =>
        HttpResponse.json(
          { code: 'invalid_request', message: 'resource URI already registered in this realm' },
          { status: 400 }
        )
      )
    )

    renderTab(true)
    await user.click(await screen.findByTestId('create-external-mcp-resource-button'))
    await user.type(
      await screen.findByTestId('external-mcp-uri-input'),
      'https://raced.example.com'
    )
    await user.type(screen.getByTestId('external-mcp-display-name-input'), 'Raced')
    await user.click(screen.getByTestId('external-mcp-submit-button'))

    // The rejection stays under the URI field and the dialog stays open — closing would read as "saved" (US-MSA-001 S3).
    expect(await screen.findByTestId('external-mcp-uri-server-error')).toHaveTextContent(
      /already registered/i
    )
    expect(screen.getByTestId('external-mcp-resource-dialog')).toBeInTheDocument()
  })

  it('disables every write entry without settings.manage while the list stays readable', async () => {
    renderTab(false)
    await screen.findByTestId('external-mcp-row-res-001-display-name')
    expect(screen.getByTestId('create-external-mcp-resource-button')).toBeDisabled()
    expect(screen.getByTestId('external-mcp-row-res-001-edit-button')).toBeDisabled()
    expect(screen.getByTestId('external-mcp-row-res-001-delete-button')).toBeDisabled()
    expect(screen.getAllByTestId('external-mcp-enabled-switch')[0]).toBeDisabled()
  })

  it('edits scopes with an immutable URI: PUT carries the full mutable-field set', async () => {
    const user = userEvent.setup()
    const puts: Array<Record<string, unknown>> = []
    server.use(
      http.put('/api/mcp-resources/:resourceId', async ({ request }) => {
        puts.push((await request.json()) as Record<string, unknown>)
        return HttpResponse.json({ ...ITEM, scopes: ['notes:read', 'notes:write'] })
      })
    )

    renderTab(true)
    await user.click(await screen.findByTestId('external-mcp-row-res-001-edit-button'))

    // The URI is the token audience; not editable in place.
    expect(await screen.findByTestId('external-mcp-uri-input')).toBeDisabled()

    await user.type(screen.getByTestId('external-mcp-scope-input-field'), 'notes:write')
    await user.click(screen.getByTestId('external-mcp-scope-add-button'))
    await user.click(screen.getByTestId('external-mcp-submit-button'))

    await waitFor(() => expect(puts).toHaveLength(1))
    expect(puts[0]).toEqual({
      displayName: 'Example MCP',
      scopes: ['notes:read', 'notes:write'],
      enabled: true,
    })
  })

  it('toggles enabled directly with NO confirmation dialog and shows the standing consequence hint on every row', async () => {
    const user = userEvent.setup()
    const puts: Array<Record<string, unknown>> = []
    server.use(
      http.put('/api/mcp-resources/:resourceId', async ({ request }) => {
        puts.push((await request.json()) as Record<string, unknown>)
        return HttpResponse.json({ ...ITEM, enabled: false })
      })
    )

    renderTab(true)
    // Per-row standing hint: every entry's disable has the same blast radius here.
    const hints = await screen.findAllByTestId('external-mcp-disable-hint')
    expect(hints).toHaveLength(2)
    expect(hints[0]).toHaveTextContent(/re-enabling does not restore/i)

    await user.click(screen.getAllByTestId('external-mcp-enabled-switch')[0])

    // US-MSA-002 S1: submits immediately, no confirm dialog (confirm belongs to delete).
    await waitFor(() => expect(puts).toHaveLength(1))
    expect(screen.queryByTestId('delete-confirmation-dialog')).not.toBeInTheDocument()
    expect(puts[0]).toEqual({
      displayName: 'Example MCP',
      scopes: ['notes:read'],
      enabled: false,
    })
  })

  it('recovers a failed toggle via refetch and the inline status-unconfirmed retry', async () => {
    const user = userEvent.setup()
    server.use(
      http.put('/api/mcp-resources/:resourceId', () =>
        HttpResponse.json({ code: 'internal', message: 'boom' }, { status: 500 })
      )
    )
    // Recovery refetch fails twice (query options pin retry: 1) before the row locks
    // "unconfirmed"; the retry button's refetch then succeeds.
    let listFetchCount = 0
    server.use(
      http.get('/api/mcp-resources', () => {
        listFetchCount += 1
        if (listFetchCount <= 1) {
          return HttpResponse.json({ items: [ITEM] })
        }
        if (listFetchCount <= 3) {
          return HttpResponse.json({ message: 'gateway down' }, { status: 502 })
        }
        return HttpResponse.json({ items: [{ ...ITEM, enabled: false }] })
      })
    )

    renderTab(true)
    await user.click((await screen.findAllByTestId('external-mcp-enabled-switch'))[0])

    // Row must not trust the pre-toggle state: locked "unconfirmed" until a real fetch lands.
    const statusError = await screen.findByTestId('external-mcp-status-error')
    expect(statusError).toHaveTextContent(/unconfirmed/i)
    expect(screen.getAllByTestId('external-mcp-enabled-switch')[0]).toBeDisabled()
    // The lock covers edit entry too: its PUT seeds enabled from the untrusted row.
    expect(screen.getByTestId('external-mcp-row-res-001-edit-button')).toBeDisabled()

    await user.click(screen.getByTestId('external-mcp-status-retry-button'))
    await waitFor(() =>
      expect(screen.queryByTestId('external-mcp-status-error')).not.toBeInTheDocument()
    )
    expect(screen.getAllByTestId('external-mcp-enabled-switch')[0]).toBeEnabled()
    expect(screen.getByTestId('external-mcp-row-res-001-edit-button')).toBeEnabled()
  })

  it('keeps a row locked while another row’s earlier toggle is still in flight', async () => {
    const user = userEvent.setup()
    let resolveFirst!: () => void
    const firstPut = new Promise<void>((resolve) => {
      resolveFirst = resolve
    })
    server.use(
      http.put('/api/mcp-resources/:resourceId', async ({ params }) => {
        // res-001's PUT held; res-002 completes immediately — the finishing order that breaks a single-slot lock.
        if (params.resourceId === 'res-001') {
          await firstPut
          return HttpResponse.json({ ...ITEM, enabled: false })
        }
        return HttpResponse.json({ ...EMPTY_ITEM, enabled: true })
      })
    )

    renderTab(true)
    const switches = await screen.findAllByTestId('external-mcp-enabled-switch')
    await user.click(switches[0]) // res-001: PUT held in flight
    await user.click(screen.getAllByTestId('external-mcp-enabled-switch')[1]) // res-002: completes

    // res-002 finishing first releases only its own lock; a single-slot lock would
    // invite a second stale-snapshot PUT flipping res-001 back.
    await waitFor(() =>
      expect(screen.getAllByTestId('external-mcp-enabled-switch')[1]).toBeEnabled()
    )
    expect(screen.getAllByTestId('external-mcp-enabled-switch')[0]).toBeDisabled()

    resolveFirst()
    await waitFor(() =>
      expect(screen.getAllByTestId('external-mcp-enabled-switch')[0]).toBeEnabled()
    )
  })

  it('deletes after a second confirmation that spells out delete == disable; cancel issues nothing', async () => {
    const user = userEvent.setup()
    const deletes: string[] = []
    server.use(
      http.delete('/api/mcp-resources/:resourceId', ({ params }) => {
        deletes.push(String(params.resourceId))
        return new HttpResponse(null, { status: 204 })
      })
    )

    renderTab(true)
    await user.click(await screen.findByTestId('external-mcp-row-res-001-delete-button'))

    // Confirm copy carries the equivalence: an immediate cut of new authorizations AND renewals.
    const dialog = await screen.findByTestId('delete-confirmation-dialog')
    expect(dialog).toHaveTextContent(/equivalent to disabling/i)
    expect(dialog).toHaveTextContent(/renewals are rejected/i)

    await user.click(screen.getByTestId('cancel-delete-button'))
    expect(screen.queryByTestId('delete-confirmation-dialog')).not.toBeInTheDocument()
    expect(deletes).toHaveLength(0)

    await user.click(screen.getByTestId('external-mcp-row-res-001-delete-button'))
    await user.click(await screen.findByTestId('confirm-delete-button'))
    await waitFor(() => expect(deletes).toEqual(['res-001']))
  })

  it('rejects charset-invalid scope tokens at entry (mirror of the server RFC 6749 validator)', async () => {
    const user = userEvent.setup()
    renderTab(true)
    await user.click(await screen.findByTestId('external-mcp-row-res-001-edit-button'))

    // An inner space survives trimming but 400s on submit — and in edit mode that 400 lands
    // under the immutable URI field; the entry mirror must reject it before it becomes a chip.
    await user.type(screen.getByTestId('external-mcp-scope-input-field'), 'notes read')
    await user.click(screen.getByTestId('external-mcp-scope-add-button'))

    expect(await screen.findByTestId('external-mcp-scope-error')).toHaveTextContent(/scope-token/i)
    expect(screen.getAllByTestId('external-mcp-scope-chip')).toHaveLength(1)
    expect(screen.getByTestId('external-mcp-scope-input-field')).toHaveValue('notes read')
  })

  it('routes an edit-mode 400 to the toast, not under the immutable URI field', async () => {
    const user = userEvent.setup()
    server.use(
      http.put('/api/mcp-resources/:resourceId', () =>
        HttpResponse.json(
          {
            code: 'invalid_request',
            message: "scope 'notes:write!' must be 1-128 bytes of scope-token characters",
          },
          { status: 400 }
        )
      )
    )

    renderTab(true)
    await user.click(await screen.findByTestId('external-mcp-row-res-001-edit-button'))
    await user.type(screen.getByTestId('external-mcp-scope-input-field'), 'notes:write!')
    await user.click(screen.getByTestId('external-mcp-scope-add-button'))
    await user.click(screen.getByTestId('external-mcp-submit-button'))

    // The edit PUT carries no resourceUri: a 400 belongs to displayName/scopes; pinning it
    // under the disabled URI input would point the admin at a field they cannot edit.
    await waitFor(() =>
      expect(toast.error).toHaveBeenCalledWith(expect.stringMatching(/1-128 bytes/))
    )
    expect(screen.queryByTestId('external-mcp-uri-server-error')).not.toBeInTheDocument()
    expect(screen.getByTestId('external-mcp-resource-dialog')).toBeInTheDocument()
  })
})
