import { useState } from 'react'
import { z } from 'zod'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Textarea } from '@/components/ui/textarea'
import { PasswordInput } from '@/components/ui/password-input'
import { Dialog, DialogContent, DialogTitle, DialogDescription } from '@/components/ui/dialog'
import { useAppForm } from '@/components/ui/tanstack-form'
import { ldapConfigSchema, isLdapsUrl } from '@/lib/schemas/realm-config'
import { parseCertificates, parseMetadata } from '@/lib/enterprise-saml'
import type { ConnectionDetailResponse, UpsertConnectionRequest } from '@/lib/api-generated'
import { m } from '@/paraglide/messages'

interface Props {
  data: ConnectionDetailResponse
  manage: boolean
  save: (body: UpsertConnectionRequest, onCommit?: () => void) => void
  ask: (label: string, impact: string, run: () => void) => void
  markDirty: () => void
}
function Copy({ value }: { value: string }) {
  const [feedback, setFeedback] = useState('')
  return (
    <div className="flex flex-wrap items-center gap-2">
      <Button
        variant="outline"
        type="button"
        onClick={async () => {
          try {
            await navigator.clipboard.writeText(value)
            setFeedback(m['common.copied']())
          } catch {
            setFeedback(m['enterprise_identity.copyFail']())
          }
        }}
      >
        {m['common.copy']()}
      </Button>
      <span role="status">{feedback}</span>
    </div>
  )
}

export function ScimTokenOnceDialog({ token, close }: { token: string; close: () => void }) {
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) close()
      }}
    >
      <DialogContent
        showCloseButton={false}
        className="[&_button]:min-h-11 [&_button]:min-w-11 [&_input]:min-h-11"
      >
        <DialogTitle>SCIM Bearer</DialogTitle>
        <DialogDescription>{m['enterprise_identity.once']()}</DialogDescription>
        <PasswordInput aria-label="SCIM Bearer" readOnly autoComplete="off" value={token} />
        <Copy value={token} />
        <Button onClick={close}>{m['common.close']()}</Button>
      </DialogContent>
    </Dialog>
  )
}

export function EnterpriseScimPanel({ data, manage, save, markDirty }: Props) {
  const [source, setSource] = useState(
    (data.config as { stableIdSource?: string }).stableIdSource ?? 'externalId'
  )
  const info = data.scimToken
  return (
    <>
      {data.scimBaseUrl && (
        <>
          <p>SCIM Base URL</p>
          <code>{data.scimBaseUrl}</code>
          <Copy value={data.scimBaseUrl} />
        </>
      )}
      <p>
        {info?.hasActiveToken
          ? 'Bearer · ' + info.tokenPrefix + '…'
          : m['enterprise_identity.inactive']()}
      </p>
      <p>
        {m['enterprise_identity.last']()} · {info?.lastUsedAt ?? '—'}
      </p>
      <label className="block">
        {m['enterprise_identity.source']()}
        <select
          disabled={!manage}
          value={source}
          onChange={(e) => {
            markDirty()
            setSource(e.target.value)
          }}
        >
          <option>externalId</option>
          <option>userName</option>
        </select>
      </label>
      {manage && (
        <Button onClick={() => save({ config: { stableIdSource: source } })}>
          {m['common.save']()}
        </Button>
      )}
    </>
  )
}

function configText(data: ConnectionDetailResponse, key: string) {
  const value = (data.config as Record<string, unknown>)?.[key]
  return typeof value === 'string' ? value : ''
}

const samlSchema = z.object({
  idpEntityId: z.string().trim().min(1),
  ssoUrl: z.url({ protocol: /^https$/ }),
  nameIdFormat: z.string(),
  stableIdAttribute: z.string(),
  emailAttribute: z.string(),
  displayNameAttribute: z.string(),
  pem: z.string(),
})
export function EnterpriseSamlForm({ data, manage, save, markDirty, ask }: Props) {
  const [xml, setXml] = useState('')
  const [error, setError] = useState('')
  const [now] = useState(Date.now)
  const [removed, setRemoved] = useState<string[]>([])
  const current = data.idpCertificates ?? []
  const form = useAppForm({
    schema: samlSchema,
    defaultValues: {
      idpEntityId: configText(data, 'idpEntityId'),
      ssoUrl: configText(data, 'ssoUrl'),
      nameIdFormat: configText(data, 'nameIdFormat'),
      stableIdAttribute: configText(data, 'stableIdAttribute'),
      emailAttribute: configText(data, 'emailAttribute'),
      displayNameAttribute: configText(data, 'displayNameAttribute'),
      pem: '',
    },
    onSubmit: async ({ value: { pem, ...config } }) => {
      if (error === m['enterprise_identity.badXml']()) return
      try {
        const idpCertificates = await parseCertificates(pem)
        for (const cert of current) {
          const included = idpCertificates.some(
            (item) =>
              item.fingerprintSha256 === cert.fingerprintSha256.replace(/:/g, '').toLowerCase()
          )
          if (included === removed.includes(cert.fingerprintSha256)) throw new Error()
        }
        setError('')
        save({ config: { ...config, idpCertificates } })
      } catch {
        setError(m['enterprise_identity.invalidCert']())
        document.getElementById('esi-pem')?.focus()
      }
    },
  })
  function loadXml(value: string) {
    markDirty()
    setXml(value)
    try {
      const parsed = parseMetadata(value)
      form.setFieldValue('idpEntityId', parsed.idpEntityId)
      form.setFieldValue('ssoUrl', parsed.ssoUrl)
      form.setFieldValue('pem', parsed.pem)
      setError('')
    } catch {
      form.setFieldValue('pem', '')
      setError(value ? m['enterprise_identity.badXml']() : '')
    }
  }
  const fields = {
    idpEntityId: 'IdP Entity ID',
    ssoUrl: 'SSO URL',
    nameIdFormat: 'NameID Format',
    stableIdAttribute: m['enterprise_identity.stable'](),
    emailAttribute: m['settings.ldap.mail_attribute_label'](),
    displayNameAttribute: m['settings.ldap.display_name_attribute_label'](),
  }
  return (
    <>
      {[
        ['SP Entity ID', data.spEntityId],
        ['ACS URL', data.acsUrl],
        ['SP XML', data.spMetadataXml],
      ].map(
        ([label, value]) =>
          value && (
            <div key={label} className="space-y-1">
              <label>
                {label}
                <Textarea readOnly value={value} className="font-mono text-xs" />
              </label>
              <Copy value={value} />
            </div>
          )
      )}
      {data.spMetadataXml && (
        <Button variant="outline" asChild>
          <a
            className="min-h-11"
            download="sp-metadata.xml"
            href={'data:application/xml;charset=utf-8,' + encodeURIComponent(data.spMetadataXml)}
          >
            {m['enterprise_identity.download']()}
          </a>
        </Button>
      )}
      {manage && (
        <div className="space-y-2">
          <label>
            {m['enterprise_identity.import']()}
            <Textarea value={xml} onChange={(e) => loadXml(e.target.value)} />
          </label>
          <Input
            aria-label="IdP XML"
            type="file"
            accept=".xml"
            onChange={async (e) => {
              const file = e.target.files?.[0]
              if (file) loadXml(await file.text())
            }}
          />
        </div>
      )}
      <form
        className="grid gap-4"
        onChange={markDirty}
        onSubmit={(e) => {
          e.preventDefault()
          void form.handleSubmit()
        }}
      >
        {(Object.keys(fields) as Array<keyof typeof fields>).map((name) => (
          <form.Field key={name} name={name}>
            {(field) => {
              const invalid = field.state.meta.errors.length > 0
              return (
                <div>
                  <label>
                    {fields[name]}
                    <Input
                      disabled={!manage}
                      required={name === 'idpEntityId' || name === 'ssoUrl'}
                      aria-invalid={invalid}
                      aria-describedby={invalid ? name + '-error' : undefined}
                      value={field.state.value}
                      onChange={(e) => field.handleChange(e.target.value)}
                    />
                  </label>
                  {invalid && (
                    <p id={name + '-error'} role="alert">
                      {name === 'ssoUrl' ? 'https://…' : m['enterprise_identity.invalid']()}
                    </p>
                  )}
                </div>
              )
            }}
          </form.Field>
        ))}
        {current
          .filter((c) => !removed.includes(c.fingerprintSha256))
          .map((c) => (
            <div key={c.fingerprintSha256}>
              <code>SHA-256 · {c.fingerprintSha256}</code>
              <p>
                {c.notAfter}{' '}
                {c.notAfter &&
                  Date.parse(c.notAfter) < now + 30 * 86400000 &&
                  m['enterprise_identity.expire']()}
              </p>
              {manage && (
                <Button
                  type="button"
                  variant="outline"
                  onClick={() =>
                    ask(
                      m['enterprise_identity.remove'](),
                      c.fingerprintSha256 + ' · ' + m['enterprise_identity.removeRisk'](),
                      () => {
                        markDirty()
                        setRemoved([...removed, c.fingerprintSha256])
                      }
                    )
                  }
                >
                  {m['enterprise_identity.remove']()}
                </Button>
              )}
            </div>
          ))}
        {manage && (
          <>
            {current.length > removed.length && <p>{m['enterprise_identity.retain']()}</p>}
            <form.Field name="pem">
              {(field) => (
                <label>
                  {m['enterprise_identity.cert']()}
                  <Textarea
                    id="esi-pem"
                    required
                    value={field.state.value}
                    aria-invalid={!!error}
                    aria-describedby={error ? 'cert-error' : undefined}
                    onChange={(e) => {
                      setError('')
                      field.handleChange(e.target.value)
                    }}
                  />
                </label>
              )}
            </form.Field>
            {error && (
              <p id="cert-error" role="alert">
                {error}
              </p>
            )}
            <form.Subscribe selector={(state) => state.isSubmitting}>
              {(submitting) => (
                <Button disabled={submitting} type="submit">
                  {submitting ? m['enterprise_identity.busy']() : m['common.save']()}
                </Button>
              )}
            </form.Subscribe>
          </>
        )}
      </form>
    </>
  )
}

export function EnterpriseOrgLdapForm({ data, manage, save, markDirty }: Props) {
  const url = configText(data, 'url')
  const form = useAppForm({
    schema: ldapConfigSchema,
    defaultValues: {
      url,
      enabled: false,
      starttls: !isLdapsUrl(url),
      baseDn: configText(data, 'baseDn'),
      bindDn: configText(data, 'bindDn'),
      bindPassword: '',
      mailAttribute: configText(data, 'mailAttribute') || 'mail',
      userFilter: configText(data, 'userFilter'),
      displayNameAttribute: configText(data, 'displayNameAttribute'),
    },
    onSubmit: ({ value: { bindPassword, ...config } }) => {
      save(
        {
          config: {
            ...config,
            bindDn: config.bindDn || null,
            displayNameAttribute: config.displayNameAttribute || null,
            caCertPem: configText(data, 'caCertPem') || null,
          },
          bindPassword: bindPassword || undefined,
        },
        () => form.setFieldValue('bindPassword', '')
      )
    },
  })
  const fields = {
    url: m['settings.ldap.url_label'](),
    baseDn: m['settings.ldap.base_dn_label'](),
    bindDn: m['settings.ldap.bind_dn_label'](),
    bindPassword: m['settings.ldap.bind_password_label'](),
    userFilter: m['settings.ldap.user_filter_label'](),
    mailAttribute: m['settings.ldap.mail_attribute_label'](),
    displayNameAttribute: m['settings.ldap.display_name_attribute_label'](),
  }
  return (
    <form
      className="grid gap-4"
      onChange={markDirty}
      onSubmit={(e) => {
        e.preventDefault()
        void form.handleSubmit()
      }}
    >
      <p>{m['enterprise_identity.directory']()}</p>
      {(Object.keys(fields) as Array<keyof typeof fields>).map(
        (name) =>
          (manage || name !== 'bindPassword') && (
            <form.Field name={name} key={name}>
              {(field) => {
                const error = field.state.meta.errors[0]?.message
                return (
                  <div>
                    <label>
                      {fields[name]}
                      <Input
                        type={name === 'bindPassword' ? 'password' : 'text'}
                        disabled={!manage}
                        autoComplete="off"
                        placeholder={
                          name === 'bindPassword' && data.hasBindPassword
                            ? m['settings.ldap.bind_password_placeholder']()
                            : undefined
                        }
                        aria-invalid={!!error}
                        aria-describedby={error ? name + '-error' : undefined}
                        value={field.state.value ?? ''}
                        onChange={(e) => {
                          field.handleChange(e.target.value)
                          if (name === 'url')
                            form.setFieldValue('starttls', !isLdapsUrl(e.target.value))
                        }}
                      />
                    </label>
                    {name === 'userFilter' && (
                      <p>{m['settings.ldap.user_filter_help']({ token: '{login}' })}</p>
                    )}
                    {error && (
                      <p role="alert" id={name + '-error'}>
                        {error}
                      </p>
                    )}
                  </div>
                )
              }}
            </form.Field>
          )
      )}
      {manage && <Button type="submit">{m['common.save']()}</Button>}
    </form>
  )
}
