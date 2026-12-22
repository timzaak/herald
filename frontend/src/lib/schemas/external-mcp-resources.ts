import { z } from 'zod'
import { m } from '@/paraglide/messages'

/**
 * Client-side mirror of the backend's external-mcp-resource write contract;
 * the server stays authoritative. Realm-uniqueness is deliberately
 * two-layer: this factory's pre-check against the loaded list (may be
 * concurrently stale) plus the server's 400, which the dialog routes back
 * to the same field.
 */
export interface ExternalMcpResourceFormValues {
  resourceUri: string
  displayName: string
  scopes: string[]
  enabled: boolean
}

function isHttpsUrl(raw: string): boolean {
  try {
    return new URL(raw).protocol === 'https:'
  } catch {
    return false
  }
}

// RFC 6749 §3.3 scope-token charset, 1–128 bytes — must mirror the backend's
// `is_scope_token` (mcp_resources.rs) so entry-time rejection matches the
// server's submit-time 400.
export function isScopeToken(raw: string): boolean {
  return (
    raw.length > 0 &&
    raw.length <= 128 &&
    [...raw].every((char) => {
      const code = char.charCodeAt(0)
      return code >= 0x21 && code <= 0x7e && char !== '"' && char !== '\\'
    })
  )
}

// existingResourceUris must exclude the edited row's own URI, or an
// unchanged URI re-save trips the duplicate check.
export const buildExternalMcpResourceSchema = (existingResourceUris: string[]) =>
  z.object({
    resourceUri: z
      .string()
      .trim()
      .min(1, { error: () => m['settings.external_mcp.validation_uri_required']() })
      .refine(isHttpsUrl, { error: () => m['settings.external_mcp.validation_uri_https']() })
      .refine((uri) => !existingResourceUris.includes(uri), {
        error: () => m['settings.external_mcp.validation_uri_duplicate'](),
      }),
    displayName: z
      .string()
      .trim()
      .min(1, { error: () => m['settings.external_mcp.validation_display_name_required']() })
      // Unicode-scalar count ([...s].length), not .max() (UTF-16 code
      // units): the server counts chars().count(), so a code-unit mirror
      // would over-block astral-heavy names the server accepts.
      .refine((raw) => [...raw].length <= 100, {
        error: () => m['settings.external_mcp.validation_display_name_too_long'](),
      }),
    // ScopesInput dedupes at entry; this refine is the submit-time guard.
    scopes: z.array(z.string()).refine((scopes) => new Set(scopes).size === scopes.length, {
      error: () => m['settings.external_mcp.scopes_duplicate'](),
    }),
    enabled: z.boolean(),
  })
