import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { m } from '@/paraglide/messages'

interface AuthorizeConfirmProps {
  clientAppName: string
  clientAppIconUrl?: string | null
  /**
   * How the client asserted its identity, passed through from the probe's
   * SDK string: `'cimd'` = self-asserted https metadata document (no local
   * profile page); anything else or absent = registered client.
   */
  clientKind?: string
  clientIdentifier?: string | null
  /** RFC 8707 resource target; null/absent = browser flow (renders nothing). */
  resourceUri?: string | null
  requestedScopes?: string[] | null
  grantedScopes?: string[] | null
  onConfirm: (approved: boolean) => void
  isLoading: boolean
}

/**
 * Shared authorize/deny card for the consent page and the device flow. The
 * external-resource props are optional and render nothing when absent, so
 * the device flow (which passes none of them) stays unchanged.
 */
export function AuthorizeConfirm({
  clientAppName,
  clientAppIconUrl,
  clientKind,
  clientIdentifier,
  resourceUri,
  requestedScopes,
  grantedScopes,
  onConfirm,
  isLoading,
}: AuthorizeConfirmProps) {
  const newScopes =
    requestedScopes && grantedScopes
      ? requestedScopes.filter((scope) => !grantedScopes.includes(scope))
      : null
  const isCimd = clientKind === 'cimd'

  return (
    <div className="space-y-6">
      <div className="space-y-1">
        <div className="flex items-center gap-3 justify-center">
          {clientAppIconUrl && (
            <img
              src={clientAppIconUrl}
              alt={`${clientAppName} icon`}
              className="w-10 h-10 rounded"
            />
          )}
          <span className="text-lg font-medium">{clientAppName}</span>
        </div>
        {/* A CIMD client has no local profile: the https identifier IS the
            client identity, and the probe already validated the metadata
            document server-side. */}
        {isCimd && clientIdentifier && (
          <p
            className="text-xs text-muted-foreground text-center break-all"
            data-testid="oauth-consent-client-identifier-label"
          >
            {m['oauth_consent.client_identifier_label']()}
            <span className="font-mono" data-testid="oauth-consent-client-identifier">
              {clientIdentifier}
            </span>
          </p>
        )}
      </div>
      <p className="text-sm text-muted-foreground text-center">
        {m['device.app_requesting_access']()}
      </p>
      {/* Shown for every whitelist hit, including the implicit own
          /mcp/{realmId} entry. */}
      {resourceUri && (
        <div className="space-y-1" data-testid="oauth-consent-resource-row">
          <p className="text-sm text-center">{m['oauth_consent.resource_label']()}</p>
          <p className="text-center">
            <code
              className="font-mono text-sm bg-muted px-2 py-1 rounded break-all"
              data-testid="oauth-consent-resource-uri"
            >
              {resourceUri}
            </code>
          </p>
        </div>
      )}
      {requestedScopes && requestedScopes.length > 0 && (
        <div className="space-y-2">
          <p className="text-sm text-center">{m['oauth_consent.scopes_label']()}</p>
          <div className="flex flex-wrap justify-center gap-2">
            {requestedScopes.map((scope) => {
              const isNew = newScopes?.includes(scope) ?? false
              return (
                <Badge
                  key={scope}
                  variant={isNew ? 'default' : grantedScopes ? 'secondary' : 'outline'}
                  data-testid="oauth-consent-scope-chip"
                  data-new={isNew ? 'true' : undefined}
                >
                  <span className="font-mono text-xs">{scope}</span>
                  {isNew && (
                    <span
                      className="ml-1 text-[10px] font-semibold uppercase"
                      data-testid="oauth-consent-scope-new"
                    >
                      {m['oauth_consent.scope_new']()}
                    </span>
                  )}
                </Badge>
              )
            })}
          </div>
        </div>
      )}
      <div className="flex gap-3">
        <Button
          onClick={() => onConfirm(true)}
          disabled={isLoading}
          loading={isLoading}
          className="flex-1"
          data-testid="device-authorize-button"
        >
          {m['device.authorize']()}
        </Button>
        <Button
          variant="outline"
          onClick={() => onConfirm(false)}
          disabled={isLoading}
          className="flex-1"
          data-testid="device-deny-button"
        >
          {m['device.deny']()}
        </Button>
      </div>
    </div>
  )
}
