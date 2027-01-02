import {
  getRealmSamlIdpConfig,
  generateStandbySamlIdpCert,
  activateStandbySamlIdpCert,
  retireSamlIdpCert,
} from '@/lib/api-generated'
import { useEicQuery, useEicAction } from '@/components/identity-center/use-eic'
import { QueryFeedback } from '@/components/identity-center/actions'
import { Button } from '@/components/ui/button'
import { m } from '@/paraglide/messages'
import { toast } from 'sonner'

export function IdpInfo({
  entity,
  sso,
  metadata,
}: {
  entity: string
  sso: string
  metadata: string
}) {
  return (
    <dl className="space-y-3 break-all">
      {[
        ['Entity ID', entity],
        ['SSO', sso],
        ['Metadata', metadata],
      ].map(([key, value]) => (
        <div key={key}>
          <dt className="font-medium">{key}</dt>
          <dd>
            {value} <Copy value={value} />
          </dd>
        </div>
      ))}
      <dd>
        <a
          className="inline-flex min-h-11 items-center underline"
          href={metadata}
          target="_blank"
          rel="noreferrer"
        >
          {m['eic.metadata']()}
        </a>
      </dd>
    </dl>
  )
}
function Copy({ value }: { value: string }) {
  return (
    <Button
      type="button"
      variant="outline"
      className="min-h-11"
      onClick={async () => {
        try {
          await navigator.clipboard.writeText(value)
          toast.success(m['eic.copied']())
        } catch {
          toast.error(m['eic.copyError']())
        }
      }}
    >
      {m['common.copy']()}
    </Button>
  )
}
export function SamlIdpTab({ canManage }: { canManage: boolean }) {
  const q = useEicQuery(['idp'], () => getRealmSamlIdpConfig())
  const action = useEicAction()
  const d = q.data
  if (!d) return <QueryFeedback query={q} />
  const previous = d.previousCertificate
  const standby = d.standbyCertificate
  const removable = standby ?? previous
  const impact = (
    <>
      <span className="block">{m['eic.switchRisk']()}</span>
      {d.affectedSpApps.map((a) => (
        <span className="block" key={a.clientAppId}>
          {a.clientName} · {a.clientId} · {a.spEntityId} ·{' '}
          {a.enabled ? m['eic.enabled']() : m['eic.appDisabled']()}
        </span>
      ))}
    </>
  )
  return (
    <section className="space-y-5 break-words">
      <QueryFeedback query={q} />
      <h2 className="text-lg font-semibold">{m['eic.idp']()}</h2>
      <p>{m['eic.idpNote']()}</p>
      <IdpInfo entity={d.idpEntityId} sso={d.ssoRedirectUrl} metadata={d.metadataUrl} />
      <p>
        {d.nameIdFormat} · {m['eic.affected']()} {d.affectedSpAppCount}
      </p>
      <div className="grid gap-4 md:grid-cols-2">
        {[d.activeCertificate, standby, previous].map(
          (c) =>
            c && (
              <article key={c.id} className="min-w-0 border p-4 rounded-lg space-y-2 break-all">
                <h3 className="font-semibold">
                  {c === previous
                    ? m['eic.previous']()
                    : c === standby
                      ? m['eic.standby']()
                      : m['eic.active']()}
                </h3>
                <p>
                  {c.subjectDn} · {c.keyId}
                </p>
                <p className="font-mono text-xs">SHA-256 · {c.fingerprintSha256}</p>
                <p>
                  {c.notBefore} → {c.notAfter}
                </p>
                <details>
                  <summary className="cursor-pointer min-h-11">PEM</summary>
                  <pre className="whitespace-pre-wrap text-xs">{c.certificatePem}</pre>
                  <Copy value={c.certificatePem} />
                </details>
              </article>
            )
        )}
      </div>
      {standby && <p>{m['eic.publish']()}</p>}
      {previous && <p>{m['eic.testLogin']()}</p>}
      {canManage && (
        <fieldset
          disabled={action.pending || q.isError}
          className="flex flex-wrap gap-3 [&_button]:min-h-11"
        >
          {d.rotationStage === 'single_active' && (
            <Button
              onClick={() =>
                action.ask({
                  title: m['eic.generate'](),
                  details: d.idpEntityId,
                  run: () => generateStandbySamlIdpCert(),
                })
              }
            >
              {m['eic.generate']()}
            </Button>
          )}
          {standby && (
            <Button
              onClick={() =>
                action.ask({
                  title: m['eic.activate'](),
                  details: (
                    <>
                      {standby.fingerprintSha256}
                      {impact}
                    </>
                  ),
                  // Activation promotes whatever standby is current server-side;
                  // re-check the reviewed fingerprint first so a concurrent
                  // rotation cannot activate a certificate the operator never saw.
                  run: async () => {
                    const fresh = await getRealmSamlIdpConfig()
                    if (fresh.error) return { error: fresh.error }
                    if (
                      fresh.data?.standbyCertificate?.fingerprintSha256 !==
                      standby.fingerprintSha256
                    ) {
                      return {
                        error: Object.assign(
                          new Error('Reviewed standby certificate is no longer current'),
                          { status: 409, code: 'EIC_SAML_CERT_ROTATION_INVALID_STATE' }
                        ),
                      }
                    }
                    return activateStandbySamlIdpCert({ body: { confirmed: true } })
                  },
                })
              }
            >
              {m['eic.activate']()}
            </Button>
          )}
          {removable && (
            <Button
              variant="outline"
              onClick={() =>
                action.ask({
                  title: m['eic.retire'](),
                  details: (
                    <>
                      {removable.fingerprintSha256}
                      {impact}
                    </>
                  ),
                  run: () =>
                    retireSamlIdpCert({
                      path: { certId: removable.id },
                      body: { confirmed: true },
                    }),
                })
              }
            >
              {m['eic.retire']()}
            </Button>
          )}
        </fieldset>
      )}
      {action.dialog}
    </section>
  )
}
