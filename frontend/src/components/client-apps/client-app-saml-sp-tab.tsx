import { useState } from 'react'
import { useMutation } from '@tanstack/react-query'
import {
  getAppSamlSpConfig,
  parseSamlSpMetadataXml,
  upsertAppSamlSpConfig,
  deleteAppSamlSpConfig,
  type AppSamlSpConfigResponse,
} from '@/lib/api-generated'
import { handleApiResponse } from '@/lib/api-utils'
import { eicError } from '@/lib/eic-error-utils'
import { resolveApiError } from '@/lib/error-utils'
import { httpsUrl, certsSchema } from '@/lib/schemas/identity-center'
import { IdpInfo } from '@/components/settings/saml-idp-tab'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Textarea } from '@/components/ui/textarea'
import { useEicQuery, useEicAction } from '@/components/identity-center/use-eic'
import { QueryFeedback } from '@/components/identity-center/actions'
import { m } from '@/paraglide/messages'

export type AppTabProps = {
  clientAppId: string
  canManage: boolean
  dirty: (value: boolean) => void
}
export function ClientAppSamlSpTab(props: AppTabProps) {
  const q = useEicQuery(['sp', props.clientAppId], () =>
    getAppSamlSpConfig({ path: { clientAppId: props.clientAppId } })
  )
  return (
    <>
      <QueryFeedback query={q} />
      {q.data && <SpForm {...props} data={q.data} />}
    </>
  )
}

function SpForm({
  clientAppId,
  data: d,
  canManage,
  dirty,
}: AppTabProps & { data: AppSamlSpConfigResponse }) {
  const path = { clientAppId }
  const action = useEicAction()
  const [xml, setXml] = useState('')
  const [source, setSource] = useState<string>()
  const [entity, setEntity] = useState(d.spEntityId ?? '')
  const [acs, setAcs] = useState(d.acsUrl ?? '')
  const [candidate, setCandidate] = useState('')
  const [pem, setPem] = useState(d.signingCertificates.map((c) => c.certificatePem).join('\n'))
  const [enabled, setEnabled] = useState(d.enabled)
  const [requestEmail, email] = useState(d.requestEmail)
  const [requestDisplayName, display] = useState(d.requestDisplayName)
  const [error, setError] = useState('')
  const [edited, setEdited] = useState(false)
  const [lastData, setLastData] = useState(d)
  // Reseed from refetched config while the form is clean; a mounted draft must
  // not silently overwrite a newer server configuration (e.g. `enabled`).
  if (d !== lastData) {
    setLastData(d)
    if (!edited) {
      setEntity(d.spEntityId ?? '')
      setAcs(d.acsUrl ?? '')
      setPem(d.signingCertificates.map((c) => c.certificatePem).join('\n'))
      setEnabled(d.enabled)
      email(d.requestEmail)
      display(d.requestDisplayName)
    }
  }
  const parse = useMutation({
    mutationFn: async () =>
      handleApiResponse(await parseSamlSpMetadataXml({ body: { metadataXml: xml } })),
    onSuccess: (p) => setCandidate(p.selectedAcsUrl ?? p.candidateAcsUrls[0] ?? ''),
  })
  const max = 256 * 1024
  function save() {
    const certs = pem.trim().split(/\s*(?=-----BEGIN CERTIFICATE-----)/)
    if (!httpsUrl.safeParse(acs).success) return setError('acs')
    if (!entity.trim()) return setError('entity')
    if (!certsSchema.safeParse(certs).success) return setError('cert')
    setError('')
    action.ask({
      title: m['eic.trust'](),
      details: (
        <>
          {d.spEntityId} {d.acsUrl} → {entity} · {acs}. {m['eic.switchRisk']()}
        </>
      ),
      run: () =>
        upsertAppSamlSpConfig({
          path,
          body: {
            enabled,
            acsUrl: acs,
            spEntityId: entity,
            spSigningCertificatesPem: certs,
            requestEmail,
            requestDisplayName,
            sourceMetadataXml: source,
          },
        }),
      failed: (err) => {
        const code = resolveApiError(err).code
        if (code === 'EIC_SAML_SP_INVALID_ACS_URL') setError('acs')
        if (code === 'EIC_SAML_SP_INVALID_CERTIFICATE') setError('cert')
        if (code === 'EIC_SAML_SP_ENTITY_CONFLICT') setError('entity')
      },
      done: () => {
        dirty(false)
        setEdited(false)
        setXml('')
        parse.reset()
        setSource(undefined)
      },
    })
  }
  return (
    <div className="space-y-5 break-words [&_button]:min-h-11 [&_button]:min-w-11 [&_input]:min-h-11 [&_input[type=checkbox]]:min-w-11">
      <IdpInfo entity={d.idpEntityId} metadata={d.idpMetadataUrl} sso={d.idpSsoRedirectUrl} />
      {d.signingCertificates.map((c) => (
        <p key={c.fingerprintSha256} className="break-all">
          SP SHA-256 · {c.fingerprintSha256} · {c.notAfter}
        </p>
      ))}
      {!d.configured && <p>{m['eic.setupSp']()}</p>}
      <fieldset
        disabled={!canManage || action.pending || parse.isPending}
        className="space-y-4 min-w-0"
        onChange={() => {
          setEdited(true)
          dirty(true)
        }}
      >
        {canManage && (
          <details>
            <summary className="min-h-11 cursor-pointer">{m['eic.import']()}</summary>
            <input
              aria-label="XML"
              type="file"
              accept=".xml"
              onChange={async (e) => {
                const file = e.target.files?.[0]
                if (!file) return
                parse.reset()
                setXml('')
                if (file.size > max) return setError('size')
                setError('')
                setXml(await file.text())
              }}
            />
            <Textarea
              aria-label="SP XML"
              value={xml}
              onChange={(e) => {
                setXml(e.target.value)
                parse.reset()
                setError('')
              }}
            />
            <Button
              disabled={!xml}
              onClick={() => (new Blob([xml]).size > max ? setError('size') : parse.mutate())}
            >
              {parse.isPending ? m['eic.loading']() : m['eic.parse']()}
            </Button>
            {error === 'size' && <p role="alert">{m['eic.size']()}</p>}
            {parse.isError && <p role="alert">{eicError(parse.error)}</p>}
            {parse.data && (
              <section className="space-y-2 break-all">
                <p>{parse.data.spEntityId}</p>
                <select
                  aria-label="ACS"
                  className="w-full min-h-11"
                  value={candidate}
                  onChange={(e) => setCandidate(e.target.value)}
                >
                  {parse.data.candidateAcsUrls.map((url) => (
                    <option key={url}>{url}</option>
                  ))}
                </select>
                {parse.data.signingCertificates.map((c) => (
                  <p key={c.fingerprintSha256}>
                    {c.fingerprintSha256} · {c.notAfter}
                  </p>
                ))}
                <Button
                  onClick={() => {
                    if (!parse.data) return
                    setEntity(parse.data.spEntityId)
                    setAcs(candidate)
                    setPem(parse.data.signingCertificates.map((c) => c.certificatePem).join('\n'))
                    setSource(xml)
                    setEdited(true)
                    dirty(true)
                  }}
                >
                  {m['eic.fill']()}
                </Button>
              </section>
            )}
          </details>
        )}
        <label className="flex items-center gap-2">
          <input type="checkbox" checked={enabled} onChange={(e) => setEnabled(e.target.checked)} />
          SAML 2.0 · {m['eic.enabled']()}
        </label>
        <label className="block space-y-1">
          SP Entity ID
          <Input
            value={entity}
            aria-invalid={error === 'entity'}
            aria-describedby="sp-entity-error"
            onChange={(e) => setEntity(e.target.value)}
          />
        </label>
        {error === 'entity' && (
          <p role="alert" id="sp-entity-error">
            {m['eic.entityConflict']()}
          </p>
        )}
        <label className="block space-y-1">
          ACS URL
          <Input
            id="saml-sp-acs-url"
            aria-invalid={error === 'acs'}
            aria-describedby="sp-acs-error"
            value={acs}
            onChange={(e) => setAcs(e.target.value)}
          />
        </label>
        {error === 'acs' && (
          <p id="sp-acs-error" role="alert">
            {m['eic.https']()}
          </p>
        )}
        <label className="block space-y-1">
          {m['eic.pem']()}
          <Textarea
            className="font-mono min-h-32"
            value={pem}
            aria-invalid={error === 'cert'}
            aria-describedby="sp-cert-error"
            onChange={(e) => setPem(e.target.value)}
          />
        </label>
        {error === 'cert' && (
          <p role="alert" id="sp-cert-error">
            {m['eic.pem']()}
          </p>
        )}
        <p>{m['eic.stable']()}</p>
        <label className="flex gap-2 items-center">
          <input type="checkbox" checked={requestEmail} onChange={(e) => email(e.target.checked)} />
          {m['eic.verified']()}
        </label>
        <label className="flex gap-2 items-center">
          <input
            type="checkbox"
            checked={requestDisplayName}
            onChange={(e) => display(e.target.checked)}
          />
          {m['eic.display']()}
        </label>
        {canManage && (
          <div className="flex flex-wrap gap-2">
            <Button onClick={save}>{m['eic.trust']()}</Button>
            {d.configured && (
              <Button
                variant="outline"
                onClick={() =>
                  action.ask({
                    title: m['eic.removeSp'](),
                    details: (
                      <>
                        {d.spEntityId} · {d.acsUrl}. {m['eic.switchRisk']()}
                      </>
                    ),
                    run: () => deleteAppSamlSpConfig({ path }),
                    done: () => {
                      dirty(false)
                      setEdited(false)
                      setEnabled(false)
                      setAcs('')
                      setEntity('')
                      setPem('')
                      setSource(undefined)
                      email(false)
                      display(false)
                    },
                  })
                }
              >
                {m['eic.removeSp']()}
              </Button>
            )}
          </div>
        )}
      </fieldset>
      {action.dialog}
    </div>
  )
}
