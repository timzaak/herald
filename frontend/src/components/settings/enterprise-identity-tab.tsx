import {
  useLayoutEffect,
  useRef,
  useState,
  useImperativeHandle,
  type Ref,
  type ReactNode,
} from 'react'
import { useQuery, type UseQueryResult } from '@tanstack/react-query'
import { CheckCircle2, Circle, TriangleAlert } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { Skeleton } from '@/components/ui/skeleton'
import { RetryAlert } from '@/components/shared'
import { ConfirmDialog } from '@/components/shared/confirm-delete-dialog'
import { UnsavedChangesGuardDialog } from '@/components/shared/unsaved-changes-guard-dialog'
import { useUnsavedChangesGuard } from '@/hooks/use-unsaved-changes-guard'
import {
  enterpriseAppsOptions,
  enterpriseOrgsOptions,
  enterpriseConnectionsOptions,
  enterpriseDetailOptions,
} from '@/data/query-options'
import { enterpriseError } from '@/lib/enterprise-identity'
import { resolveApiError } from '@/lib/error-utils'
import {
  upsertConnection,
  deleteConnection,
  disableConnection,
  enableConnection,
  pauseScim,
  resumeScim,
  rotateScimToken,
  revokeScimToken,
  type EnterpriseProtocol,
  type UpsertConnectionRequest,
} from '@/lib/api-generated'
import { m } from '@/paraglide/messages'
import {
  EnterpriseSamlForm,
  EnterpriseOrgLdapForm,
  EnterpriseScimPanel,
  ScimTokenOnceDialog,
} from './enterprise-forms'

type Leave = (action: () => void) => void
type Props = { realmId: string; manage: boolean; leave: Ref<Leave> }
function Read<T>({
  query,
  children,
  keepDraft = false,
  back,
}: {
  query: UseQueryResult<T>
  children: (data: T) => ReactNode
  keepDraft?: boolean
  back: () => void
}) {
  if (keepDraft && query.data !== undefined) return <>{children(query.data)}</>
  if (query.isError)
    return (
      <>
        <RetryAlert
          message={m['enterprise_identity.failed']()}
          onRetry={() => void query.refetch()}
        />
        <Button variant="ghost" onClick={back}>
          {m['common.back']()}
        </Button>
      </>
    )
  if (query.isPending)
    return (
      <div role="status">
        {m['common.loading']()}
        <Skeleton className="h-11" />
      </div>
    )
  return <>{children(query.data)}</>
}

export function EnterpriseIdentityTab({ realmId, manage, leave }: Props) {
  const [app, setApp] = useState('')
  const [org, setOrg] = useState('')
  const [dirty, setDirty] = useState(false)
  const [pending, setPending] = useState<(() => void) | null>(null)
  const blocker = useUnsavedChangesGuard(dirty)
  const apps = useQuery(enterpriseAppsOptions(realmId))
  const orgs = useQuery(enterpriseOrgsOptions(realmId, app))
  const change: Leave = (fn) => (dirty ? setPending(() => fn) : fn())
  useImperativeHandle(leave, () => change)
  const reset = () =>
    change(() => {
      setApp('')
      setOrg('')
    })
  const selected = orgs.data?.find((item) => item.orgId === org)
  return (
    <section className="space-y-5 text-sm [overflow-wrap:anywhere] [&_button]:min-h-11 [&_button]:whitespace-normal [&_input]:min-h-11 [&_select]:h-11 [&_select]:w-full [&_select]:rounded-lg [&_select]:border [&_select]:bg-background [&_select]:px-3">
      <h2 className="text-lg font-semibold">{m['enterprise_identity.title']()}</h2>
      {!manage && <p role="status">{m['enterprise_identity.readonly']()}</p>}
      <Read query={apps} keepDraft={dirty} back={() => window.history.back()}>
        {(items) =>
          items.length === 0 ? (
            <p>{m['enterprise_identity.empty']()}</p>
          ) : (
            <>
              <div className="grid gap-4 sm:grid-cols-2">
                <label className="min-w-0">
                  {m['enterprise_identity.app']()}
                  <select
                    value={app}
                    onChange={(e) => {
                      const id = e.target.value
                      change(() => {
                        setApp(id)
                        setOrg('')
                      })
                    }}
                  >
                    <option value="">{m['enterprise_identity.select']()}</option>
                    {items.map((a) => (
                      <option key={a.clientAppId} value={a.clientAppId}>
                        {a.name} · {a.clientId}
                      </option>
                    ))}
                  </select>
                </label>
                {app && (
                  <Read query={orgs} keepDraft={dirty} back={reset}>
                    {(list) =>
                      list.length === 0 ? (
                        <p>{m['enterprise_identity.empty']()}</p>
                      ) : (
                        <label className="min-w-0">
                          {m['enterprise_identity.org']()}
                          <select
                            value={org}
                            onChange={(e) => {
                              const id = e.target.value
                              change(() => setOrg(id))
                            }}
                          >
                            <option value="">{m['enterprise_identity.select']()}</option>
                            {list.map((o) => (
                              <option key={o.orgId} value={o.orgId}>
                                {o.name} · {o.externalId}
                              </option>
                            ))}
                          </select>
                        </label>
                      )
                    }
                  </Read>
                )}
              </div>
              {selected && (orgs.isSuccess || dirty) && (
                <Connections
                  key={JSON.stringify([app, org, manage])}
                  realm={realmId}
                  clientAppId={app}
                  orgId={org}
                  organization={[selected.name, selected.externalId].filter(Boolean).join(' · ')}
                  manage={manage}
                  change={change}
                  setDirty={setDirty}
                  dirty={dirty}
                  backToOrg={() => change(() => setOrg(''))}
                />
              )}
            </>
          )
        }
      </Read>
      <UnsavedChangesGuardDialog
        contentClassName="max-h-[90dvh] overflow-y-auto [&_button]:min-h-11"
        blocker={
          pending
            ? {
                status: 'blocked',
                reset: () => setPending(null),
                proceed: () => {
                  setDirty(false)
                  pending()
                  setPending(null)
                },
              }
            : blocker
        }
      />
    </section>
  )
}

function Connections({
  realm,
  clientAppId,
  orgId,
  organization,
  manage,
  change,
  setDirty,
  dirty,
  backToOrg,
}: {
  realm: string
  clientAppId: string
  orgId: string
  organization: string
  manage: boolean
  change: Leave
  setDirty: (dirty: boolean) => void
  dirty: boolean
  backToOrg: () => void
}) {
  const titles = { saml: 'SAML 2.0', scim: 'SCIM 2.0', ldap: m['enterprise_identity.ldap']() }
  const [protocol, setProtocol] = useState<EnterpriseProtocol>('saml')
  const [confirm, setConfirm] = useState<{ label: string; impact: string; run: () => void }>()
  const [token, setToken] = useState('')
  const [busy, setBusy] = useState(false)
  const [results, setResults] = useState<
    Partial<Record<EnterpriseProtocol, { text: string; error?: boolean; check?: boolean }>>
  >({})
  const mounted = useRef(false)
  useLayoutEffect(() => {
    mounted.current = true
    return () => {
      mounted.current = false
    }
  }, [])
  const [revision, setRevision] = useState(0)
  const overview = useQuery(enterpriseConnectionsOptions(realm, clientAppId, orgId))
  const detail = useQuery(enterpriseDetailOptions(realm, clientAppId, orgId, protocol))
  const path = { clientAppId, orgId, protocol }
  const result = results[protocol]
  const conflict =
    protocol === 'ldap'
      ? overview.data?.saml.enabled
      : protocol === 'saml' && overview.data?.ldap.enabled
  function ask(label: string, impact: string, run: () => void) {
    setConfirm({ label, impact, run })
  }
  async function refresh(preserveDraft: boolean) {
    const [, latest] = await Promise.all([
      overview.refetch({ throwOnError: true }),
      detail.refetch({ throwOnError: true }),
    ])
    if (!mounted.current) return
    if (preserveDraft && dirty && detail.data?.version === latest.data?.version) return
    setRevision((v) => v + 1)
    setDirty(false)
  }
  async function apply(operation?: () => Promise<unknown>, saved = false) {
    if (busy || !manage) return
    setBusy(true)
    let checking = !operation
    try {
      if (operation) await operation()
      if (!mounted.current) return
      checking = true
      await refresh(!operation)
      setResults((old) => ({
        ...old,
        [protocol]: operation
          ? { text: saved ? m['enterprise_identity.saved']() : m['enterprise_identity.done']() }
          : undefined,
      }))
    } catch (error) {
      const known = enterpriseError(error)?.()
      const { status } = resolveApiError(error)
      const unknown = checking || (!known && (!status || status >= 500 || status === 408))
      setResults((old) => ({
        ...old,
        [protocol]: {
          text:
            known ??
            (unknown ? m['enterprise_identity.unknown']() : m['enterprise_identity.invalid']()),
          error: true,
          check: unknown || known === m['enterprise_identity.version_conflict'](),
        },
      }))
    } finally {
      setBusy(false)
    }
  }
  function request() {
    return { path, signal: AbortSignal.timeout(20000), throwOnError: true as const }
  }
  function save(body: UpsertConnectionRequest, onCommit?: () => void) {
    const current = detail.data
    if (!current) return
    const run = () => {
      onCommit?.()
      void apply(
        () =>
          upsertConnection({ ...request(), body: { ...body, expectedVersion: current.version } }),
        !current.enabled
      )
    }
    if (current.configured) ask(m['common.save'](), m['enterprise_identity.overwrite'](), run)
    else run()
  }
  function action(label: string, impact: string, fn: () => Promise<unknown>, disabled = false) {
    return (
      <Button
        type="button"
        variant="outline"
        disabled={disabled || dirty}
        onClick={() => ask(label, impact, () => void apply(fn))}
      >
        {label}
      </Button>
    )
  }
  const back = protocol === 'saml' ? backToOrg : () => change(() => setProtocol('saml'))
  return (
    <>
      <Read query={overview} back={backToOrg}>
        {(all) => (
          <div className="grid gap-3 md:grid-cols-3">
            {(['saml', 'scim', 'ldap'] as const).map((id) => {
              const item = all[id]
              const Icon = item.paused ? TriangleAlert : item.enabled ? CheckCircle2 : Circle
              return (
                <Button
                  key={id}
                  variant="outline"
                  aria-pressed={protocol === id}
                  disabled={busy}
                  className="h-auto min-w-0 flex-col items-start p-4 text-left aria-pressed:border-foreground"
                  onClick={() => {
                    if (id !== protocol) change(() => setProtocol(id))
                  }}
                >
                  <strong>{titles[id]}</strong>
                  <span className="flex items-center gap-2">
                    <Icon />
                    {!item.configured
                      ? m['enterprise_identity.missing']()
                      : item.paused
                        ? m['enterprise_identity.paused']()
                        : item.enabled
                          ? m['common.enabled']()
                          : m['common.disabled']()}
                  </span>
                  <span className="text-xs text-muted-foreground">
                    v{item.version} {item.updatedAt && new Date(item.updatedAt).toLocaleString()}
                  </span>
                  {protocol !== id && results[id] && (
                    <span className="text-xs">{results[id]?.text}</span>
                  )}
                </Button>
              )
            })}
          </div>
        )}
      </Read>
      {overview.data?.scim.paused && (
        <p role="alert" className="flex gap-2">
          <TriangleAlert />
          {m['enterprise_identity.scim_paused']()}
        </p>
      )}
      {busy ? (
        <p role="status">{m['enterprise_identity.busy']()}</p>
      ) : (
        result && (
          <div role={result.error ? 'alert' : 'status'}>
            {result.text}
            {result.check && (
              <Button variant="outline" onClick={() => void apply()}>
                {m['enterprise_identity.check']()}
              </Button>
            )}
          </div>
        )
      )}
      {(overview.isSuccess || dirty) && (
        <Read query={detail} back={back} keepDraft={dirty}>
          {(data) => {
            const props = {
              data,
              manage,
              save,
              ask,
              markDirty: () => {
                setDirty(true)
                if (result && !result.check)
                  setResults((old) => ({ ...old, [protocol]: undefined }))
              },
            }
            const active = data.scimToken?.hasActiveToken
            return (
              <fieldset
                key={`${protocol}:${data.version}:${revision}`}
                disabled={
                  busy ||
                  !!result?.check ||
                  !overview.isSuccess ||
                  !detail.isSuccess ||
                  detail.isFetching ||
                  overview.isFetching
                }
                className="min-w-0 space-y-4 rounded-lg border p-4 sm:p-5"
              >
                <h3 className="font-semibold">
                  {titles[protocol]} · {organization}
                </h3>
                {protocol === 'saml' ? (
                  <EnterpriseSamlForm {...props} />
                ) : protocol === 'ldap' ? (
                  <EnterpriseOrgLdapForm {...props} />
                ) : (
                  <EnterpriseScimPanel {...props} />
                )}
                {conflict && (
                  <p role="status">{m['enterprise_identity.login_method_conflict']()}</p>
                )}
                {manage && data.configured && (
                  <div className="flex flex-wrap gap-2 border-t pt-4">
                    {data.enabled
                      ? action(
                          m['enterprise_identity.disable'](),
                          m['enterprise_identity.stop'](),
                          () => disableConnection(request())
                        )
                      : action(
                          m['enterprise_identity.enable'](),
                          m['enterprise_identity.start'](),
                          () => enableConnection(request()),
                          !!conflict
                        )}
                    {protocol === 'scim' && (
                      <>
                        {data.enabled &&
                          (data.paused
                            ? action(
                                m['enterprise_identity.resume'](),
                                m['enterprise_identity.start'](),
                                () => resumeScim(request())
                              )
                            : action(
                                m['enterprise_identity.pause'](),
                                m['enterprise_identity.scim_paused'](),
                                () => pauseScim(request())
                              ))}
                        {action(
                          active
                            ? m['enterprise_identity.rotate']()
                            : m['enterprise_identity.issue'](),
                          active
                            ? m['enterprise_identity.rotateRisk']()
                            : m['enterprise_identity.once'](),
                          async () => {
                            const response = await rotateScimToken(request())
                            setToken(response.data.token)
                          }
                        )}
                        {active &&
                          action(
                            m['enterprise_identity.revoke'](),
                            m['enterprise_identity.revokeRisk'](),
                            () => revokeScimToken(request())
                          )}
                      </>
                    )}
                    {action(
                      m['common.delete'](),
                      protocol === 'scim'
                        ? m['enterprise_identity.removeDirectory']()
                        : m['enterprise_identity.stop'](),
                      () => deleteConnection(request())
                    )}
                  </div>
                )}
              </fieldset>
            )
          }}
        </Read>
      )}
      {confirm && (
        <ConfirmDialog
          open
          onOpenChange={(open) => {
            if (!open) setConfirm(undefined)
          }}
          contentClassName="max-h-[90dvh] overflow-y-auto [overflow-wrap:anywhere] [&_button]:min-h-11"
          title={confirm.label}
          description={organization + ' · ' + titles[protocol] + ' — ' + confirm.impact}
          confirmLabel={confirm.label}
          cancelLabel={m['common.cancel']()}
          onConfirm={confirm.run}
        />
      )}
      {token && <ScimTokenOnceDialog token={token} close={() => setToken('')} />}
    </>
  )
}
