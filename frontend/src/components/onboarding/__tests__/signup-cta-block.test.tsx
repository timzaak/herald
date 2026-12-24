import { describe, it, expect, vi, beforeEach } from 'vitest'
import { screen, waitFor } from '@testing-library/react'
import { http, HttpResponse } from 'msw'
import { server } from '@/test/mocks/server'
import { createTestQueryClient, renderWithProviders } from '@/test/utils/render'
import { signupStatusQueryOptions } from '@/data/query-options'
import { SignupCtaBlock } from '../signup-cta-block'

// Outside a real router only the anchor contract matters (href = the computed target).
vi.mock('@tanstack/react-router', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@tanstack/react-router')>()
  return {
    ...actual,
    Link: ({
      to,
      children,
      ...rest
    }: {
      to?: string
      children?: React.ReactNode
    } & Record<string, unknown>) => (
      <a href={to} {...rest}>
        {children}
      </a>
    ),
  }
})

const ADMIN_REALM_CONTEXT = { realmId: 'admin', isCustomDomain: false }

// Visibility is fail-closed on both inputs (status query + realm): loading, disabled,
// failed query and tenant realms must keep the block off the login page.
describe('SignupCtaBlock visibility (fail-closed)', () => {
  let statusRequests: string[] = []

  beforeEach(() => {
    statusRequests = []
  })

  it('does not offer cross-realm platform signup on a bound custom host even with cached enabled status', () => {
    const queryClient = createTestQueryClient()
    queryClient.setQueryData(signupStatusQueryOptions('admin').queryKey, { enabled: true })
    renderWithProviders(
      <SignupCtaBlock realmContext={{ realmId: 'admin', isCustomDomain: true }} />,
      queryClient
    )
    expect(screen.queryByTestId('signup-cta-block')).not.toBeInTheDocument()
    queryClient.clear()
  })

  it('GIVEN the platform signup switch is enabled WHEN the block mounts THEN it renders and links into the admin realm signup page', async () => {
    server.use(
      http.get('/api/auth/:realmId/signup/status', ({ params }) => {
        statusRequests.push(String(params.realmId))
        return HttpResponse.json({ enabled: true })
      })
    )

    renderWithProviders(<SignupCtaBlock realmContext={ADMIN_REALM_CONTEXT} />)

    const block = await screen.findByTestId('signup-cta-block')
    expect(block).toBeInTheDocument()
    expect(screen.getByTestId('signup-cta-link')).toHaveAttribute('href', '/admin/auth/signup')
    expect(statusRequests).toEqual(['admin'])
  })

  it('GIVEN the platform switch is enabled but the resolved realm is a tenant realm WHEN the status settles THEN nothing renders', async () => {
    // The audience gate lives in the component: a tenant login page must not leak platform copy.
    let hits = 0
    server.use(
      http.get('/api/auth/:realmId/signup/status', () => {
        hits += 1
        return HttpResponse.json({ enabled: true })
      })
    )

    const { container } = renderWithProviders(
      <SignupCtaBlock realmContext={{ realmId: 'acme', isCustomDomain: false }} />
    )

    await waitFor(() => {
      expect(hits).toBe(1)
    })

    expect(container.textContent).toBe('')
  })

  it.each([
    ['a disabled switch', () => HttpResponse.json({ enabled: false })],
    ['a failed status query', () => new HttpResponse(null, { status: 500 })],
  ])(
    'GIVEN %s WHEN the status settles THEN nothing renders and no error detail leaks',
    async (_label, respond) => {
      let hits = 0
      server.use(
        http.get('/api/auth/:realmId/signup/status', () => {
          hits += 1
          return respond()
        })
      )

      const { container } = renderWithProviders(
        <SignupCtaBlock realmContext={ADMIN_REALM_CONTEXT} />
      )

      // Wait until the status resolved so the absence below is the settled decision.
      await waitFor(() => {
        expect(hits).toBe(1)
      })

      expect(screen.queryByTestId('signup-cta-block')).not.toBeInTheDocument()
      expect(screen.queryByTestId('signup-cta-link')).not.toBeInTheDocument()
      expect(container.textContent).toBe('')
    }
  )
})
