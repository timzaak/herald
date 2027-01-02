import { eicStatus } from '@/lib/eic-error-utils'
import { useState } from 'react'
import {
  getAppScimOutboundConfig,
  upsertAppScimOutboundConfig,
  listAppScimProvisioningLinks,
  retryScimProvisioningLink,
  type AppScimOutboundConfigResponse,
} from '@/lib/api-generated'
import { resolveApiError } from '@/lib/error-utils'
import { httpsUrl } from '@/lib/schemas/identity-center'
import { useDebounce } from '@/hooks/use-debounce'
import { useEicQuery, useEicAction } from '@/components/identity-center/use-eic'
import { QueryFeedback, Pages } from '@/components/identity-center/actions'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { PasswordInput } from '@/components/ui/password-input'
import { ScimConflictReviewDialog } from './scim-conflict-review-dialog'
import type { AppTabProps } from './client-app-saml-sp-tab'
import { m } from '@/paraglide/messages'

type Props = AppTabProps & { assignmentRequired: boolean; security: () => void }

export function ClientAppScimOutboundTab(props: Props) {
  const q = useEicQuery(['scim', props.clientAppId], () =>
    getAppScimOutboundConfig({ path: { clientAppId: props.clientAppId } })
  )
  return (
    <section className="space-y-5 break-words [&_button]:min-h-11 [&_button]:min-w-11 [&_input]:min-h-11 [&_input[type=checkbox]]:min-w-11">
      <QueryFeedback query={q} />
      {q.data && <Config {...props} data={q.data} />}
      <Links {...props} />
    </section>
  )
}
function Config({
  clientAppId,
  canManage,
  dirty,
  assignmentRequired,
  security,
  data,
}: Props & { data: AppScimOutboundConfigResponse }) {
  const [baseUrl, setUrl] = useState(data.baseUrl ?? '')
  const [enabled, setEnabled] = useState(data.enabled)
  const [mustRetype, setMustRetype] = useState(false)
  const [token, setToken] = useState('')
  const [error, setError] = useState('')
  const [edited, setEdited] = useState(false)
  const [lastData, setLastData] = useState(data)
  const action = useEicAction()
  // The backend stores the endpoint without a trailing slash; compare the
  // same way or an unchanged endpoint would demand a fresh bearer token.
  const sameEndpoint = (a: string, b: string) => a.replace(/\/$/, '') === b.replace(/\/$/, '')
  const keep = data.configured && data.hasBearerToken && sameEndpoint(baseUrl, data.baseUrl ?? '')
  // Reseed from refetched config while the form is clean; a mounted draft must
  // not silently overwrite a newer server configuration (e.g. `enabled`).
  if (data !== lastData) {
    setLastData(data)
    if (!edited) {
      setUrl(data.baseUrl ?? '')
      setEnabled(data.enabled)
    }
  }
  function save() {
    if (!httpsUrl.safeParse(baseUrl).success) {
      setToken('')
      return setError('url')
    }
    if ((!keep || mustRetype) && !token.trim()) return setError('token')
    setError('')
    action.ask({
      title: m['eic.saveScim'](),
      details: (
        <>
          {data.baseUrl} → {baseUrl}. {m['eic.scimRisk']()}
        </>
      ),
      run: () =>
        upsertAppScimOutboundConfig({
          path: { clientAppId },
          body: { baseUrl, enabled, ...(token.trim() ? { bearerToken: token.trim() } : {}) },
        }),
      done: () => {
        setMustRetype(false)
        dirty(false)
        setEdited(false)
        setToken('')
      },
      failed: (e) => {
        // Conservative retype on unknown outcome stays, but a generic failure
        // must not be attributed to the token field inline — the dialog/toast
        // carries the real error; the next save re-surfaces the retype guard.
        setMustRetype(Boolean(token.trim()))
        setToken('')
        setError(resolveApiError(e).code === 'EIC_SCIM_INVALID_ENDPOINT' ? 'url' : '')
      },
    })
  }
  return (
    <>
      <fieldset
        className="space-y-3"
        disabled={!canManage || action.pending}
        onChange={() => {
          setEdited(true)
          dirty(true)
        }}
      >
        {!assignmentRequired && (
          <p>
            {m['eic.prerequisite']()}{' '}
            <Button variant="outline" onClick={security}>
              {m['eic.security']()}
            </Button>
          </p>
        )}
        <label className="flex gap-2 items-center">
          <input
            type="checkbox"
            disabled={!assignmentRequired && !enabled}
            checked={enabled}
            onChange={(e) => setEnabled(e.target.checked)}
          />
          SCIM · {m['eic.enabled']()}
        </label>
        <label className="block space-y-1">
          SCIM Base URL
          <Input
            value={baseUrl}
            aria-invalid={error === 'url'}
            aria-describedby="scim-url-error"
            onChange={(e) => {
              setToken('')
              setUrl(e.target.value)
              setError('')
            }}
          />
        </label>
        {error === 'url' && (
          <p role="alert" id="scim-url-error">
            {m['eic.https']()} {m['eic.endpoint']()}
          </p>
        )}
        {keep && (
          <p>
            {m['eic.sealed']()} {data.credentialsUpdatedAt}
          </p>
        )}
        {canManage && (
          <>
            <label className="block space-y-1">
              Bearer token
              <PasswordInput
                autoComplete="new-password"
                value={token}
                aria-invalid={error === 'token'}
                aria-describedby="token-error"
                onChange={(e) => setToken(e.target.value)}
              />
            </label>
            {error === 'token' && (
              <p id="token-error" role="alert">
                {m['eic.tokenRequired']()}
              </p>
            )}
            <Button disabled={enabled && !assignmentRequired} onClick={save}>
              {m['eic.saveScim']()}
            </Button>
          </>
        )}
      </fieldset>
      {action.dialog}
    </>
  )
}

function Links({ clientAppId, canManage }: AppTabProps) {
  const action = useEicAction()
  const [page, setPage] = useState(1)
  const [status, setStatus] = useState('')
  const [search, setSearch] = useState('')
  // Only the debounced value reaches the query key: typing fires no requests.
  const debouncedSearch = useDebounce(search)
  const [selected, select] = useState('')
  const q = useEicQuery(['links', clientAppId, page, status, debouncedSearch], () =>
    listAppScimProvisioningLinks({
      path: { clientAppId },
      query: { page, status: status || undefined, search: debouncedSearch || undefined },
    })
  )
  const link = q.data?.items.find((l) => l.linkId === selected)
  return (
    <div className="space-y-4">
      <h2 className="font-semibold">{m['eic.tasks']()}</h2>
      <Input
        aria-label={m['eic.email']()}
        placeholder={m['eic.email']()}
        value={search}
        onChange={(e) => {
          setPage(1)
          setSearch(e.target.value)
        }}
      />
      <select
        className="min-h-11 border rounded-md bg-background"
        aria-label={m['eic.tasks']()}
        value={status}
        onChange={(e) => {
          setPage(1)
          setStatus(e.target.value)
        }}
      >
        <option value="">{m['eic.all']()}</option>
        {[
          'provisioning',
          'reactivating',
          'ready',
          'conflict_pending',
          'conflict_cancelled',
          'provision_failed',
          'reactivate_failed',
          'deactivating',
          'deactivated',
          'deactivate_failed',
        ].map((s) => (
          <option key={s} value={s}>
            {eicStatus(s)}
          </option>
        ))}
      </select>
      <Button variant="outline" disabled={q.isFetching} onClick={() => q.refetch()}>
        {m['eic.refresh']()}
      </Button>
      <QueryFeedback query={q} />
      {q.data?.items.length === 0 && <p>{m['eic.noTasks']()}</p>}
      {q.data?.items.map((l) => (
        <article className="space-y-2 border-b py-3" key={l.linkId}>
          <strong>{l.heraldEmail}</strong>
          <p>
            Herald · {l.hasEffectiveAssignment ? m['eic.assigned']() : m['eic.removed']()} ·{' '}
            {eicStatus(l.heraldAccessStatus)}
          </p>
          <p>
            SCIM ·{' '}
            {[eicStatus(l.linkStatus), l.remoteUserId, l.remoteUserName]
              .filter(Boolean)
              .join(' · ')}
          </p>
          <p>
            {[
              l.taskOperation && eicStatus(l.taskOperation),
              l.taskStatus && eicStatus(l.taskStatus),
              l.attemptCount != null && m['eic.attempts']() + ' ' + l.attemptCount,
              l.nextRunAt,
            ]
              .filter(Boolean)
              .join(' · ')}
          </p>
          {l.outcomeUnknown && <p role="status">{m['eic.unknown']()}</p>}
          <p>{l.lastErrorMessage}</p>
          <p>{m['eic.session']()}</p>
          {canManage && l.canRetry && (
            <Button
              disabled={action.pending}
              onClick={() =>
                action.ask({
                  title: m['common.retry'](),
                  details: (
                    <>
                      {l.heraldEmail} · {eicStatus(l.taskOperation)}. {m['eic.scimRisk']()}
                    </>
                  ),
                  run: () => retryScimProvisioningLink({ path: { clientAppId, linkId: l.linkId } }),
                })
              }
            >
              {m['common.retry']()}
            </Button>
          )}
          {canManage && l.canResolveConflict && l.conflictSummary && (
            <Button onClick={() => select(l.linkId)}>{m['eic.review']()}</Button>
          )}
        </article>
      ))}
      {canManage && link && <ScimConflictReviewDialog link={link} close={() => select('')} />}
      {q.data && <Pages page={page} total={q.data.total} size={q.data.pageSize} change={setPage} />}
      {action.dialog}
    </div>
  )
}
