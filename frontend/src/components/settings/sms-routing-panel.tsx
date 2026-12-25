import { useMemo, useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { toast } from 'sonner'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Badge } from '@/components/ui/badge'
import { PasswordInput } from '@/components/ui/password-input'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui/select'
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from '@/components/ui/alert-dialog'
import {
  deleteSmsRoutingConfig,
  upsertSmsRoutingConfig,
  type SmsChannelInput,
} from '@/lib/api-generated'
import { smsRoutingQueryOptions, queryKeys } from '@/data/query-options'
import { getErrorMessage } from '@/lib/error-utils'
import { m } from '@/paraglide/messages'
import type { SmsStatusResponse } from '@/lib/api-generated/types.gen'

// Multi-channel SMS region-routing panel (US-SP-005 / US-SP-006): reads/writes
// the dedicated /api/configs/sms/routing endpoints, never the generic
// /api/configs; the backend stays the authoritative 400 source.

/** Quick-pick chips for common regions (the free-text input accepts any ISO code). */
const COMMON_REGIONS = ['CN', 'US', 'CA', 'GB', 'SG', 'JP', 'HK', 'TW'] as const

const MAX_CHANNELS = 16

interface ChannelTemplateDraft {
  locale: string
  templateId: string
}

interface ChannelDraft {
  id: string
  name: string
  provider: 'aliyun' | 'twilio'
  aliyunAccessKeyId: string
  aliyunSignName: string
  twilioAccountSid: string
  twilioFrom: string
  secret: string
  hasSecret: boolean
  defaultLocale: string
  defaultTemplateId: string
  templates: ChannelTemplateDraft[]
}

interface RouteDraft {
  id: string
  name: string
  /** Comma/space separated uppercase ISO 3166-1 alpha-2 codes. */
  regionsText: string
  channelId: string
}

function parseRegions(text: string): string[] {
  return [
    ...new Set(
      text
        .split(/[,\s]+/)
        .map((r) => r.trim().toUpperCase())
        .filter((r) => r.length > 0)
    ),
  ]
}

// Cross-route region conflicts (US-SP-005): region → route names claiming it;
// within-route duplicates are collapsed by `parseRegions`.
function findOverlappingRegions(routes: RouteDraft[]): Map<string, string[]> {
  const owners = new Map<string, string[]>()
  for (const route of routes) {
    for (const region of parseRegions(route.regionsText)) {
      const list = owners.get(region) ?? []
      if (!list.includes(route.name || route.id)) list.push(route.name || route.id)
      owners.set(region, list)
    }
  }
  return new Map([...owners.entries()].filter(([, names]) => names.length > 1))
}

function normalizeLocaleTag(tag: string): string {
  // Display-level normalization for duplicate detection only; the backend is
  // the BCP 47 authority.
  return tag.trim().replace(/_/g, '-')
}

function duplicateTemplateLocales(templates: ChannelTemplateDraft[]): string[] {
  const seen = new Map<string, number>()
  for (const t of templates) {
    const key = normalizeLocaleTag(t.locale).toLowerCase()
    if (!key) continue
    seen.set(key, (seen.get(key) ?? 0) + 1)
  }
  return [...seen.entries()].filter(([, count]) => count > 1).map(([key]) => key)
}

function toChannelDraft(channel: {
  id: string
  name: string
  provider: string
  aliyunAccessKeyId?: string | null
  aliyunSignName?: string | null
  twilioAccountSid?: string | null
  twilioFrom?: string | null
  hasSecret: boolean
  defaultLocale: string
  defaultTemplateId: string
  templates: { [key: string]: string }
}): ChannelDraft {
  return {
    id: channel.id,
    name: channel.name,
    provider: channel.provider === 'twilio' ? 'twilio' : 'aliyun',
    aliyunAccessKeyId: channel.aliyunAccessKeyId ?? '',
    aliyunSignName: channel.aliyunSignName ?? '',
    twilioAccountSid: channel.twilioAccountSid ?? '',
    twilioFrom: channel.twilioFrom ?? '',
    secret: '',
    hasSecret: channel.hasSecret,
    defaultLocale: channel.defaultLocale || 'en',
    defaultTemplateId: channel.defaultTemplateId,
    templates: Object.entries(channel.templates ?? {}).map(([locale, templateId]) => ({
      locale,
      templateId,
    })),
  }
}

function toChannelInput(channel: ChannelDraft): SmsChannelInput {
  const secret = channel.secret.trim()
  return {
    id: channel.id.trim(),
    name: channel.name.trim(),
    provider: channel.provider,
    ...(channel.provider === 'aliyun'
      ? {
          aliyunAccessKeyId: channel.aliyunAccessKeyId.trim() || null,
          aliyunSignName: channel.aliyunSignName.trim() || null,
        }
      : {
          twilioAccountSid: channel.twilioAccountSid.trim() || null,
          twilioFrom: channel.twilioFrom.trim() || null,
        }),
    // Blank secret = keep the stored one (backend treats absence as keep).
    ...(secret ? { secret } : {}),
    defaultLocale: normalizeLocaleTag(channel.defaultLocale) || 'en',
    defaultTemplateId: channel.defaultTemplateId.trim(),
    templates: Object.fromEntries(
      channel.templates
        .filter((t) => normalizeLocaleTag(t.locale) && t.templateId.trim())
        .map((t) => [normalizeLocaleTag(t.locale), t.templateId.trim()])
    ),
  }
}

export interface SmsRoutingPanelProps {
  realmId: string
  canManage: boolean
  smsStatus: SmsStatusResponse | null
  /** Phone-login realm switch: the delete guard (400) only fires when it is on. */
  phoneLoginEnabled: boolean
}

export function SmsRoutingPanel({
  realmId,
  canManage,
  smsStatus,
  phoneLoginEnabled,
}: SmsRoutingPanelProps) {
  const queryClient = useQueryClient()
  const routingQuery = useQuery(smsRoutingQueryOptions(realmId))

  const invalidateRoutingSurfaces = () => {
    void queryClient.invalidateQueries({ queryKey: queryKeys.smsRouting(realmId) })
    void queryClient.invalidateQueries({ queryKey: queryKeys.smsStatus(realmId) })
    void queryClient.invalidateQueries({ queryKey: queryKeys.userPhoneStatus() })
  }

  if (routingQuery.isPending) {
    return (
      <Card data-testid="sms-routing-panel">
        <CardContent>
          <p className="py-4 text-sm text-muted-foreground" data-testid="sms-routing-loading">
            {m['settings.sms_routing.loading']()}
          </p>
        </CardContent>
      </Card>
    )
  }

  if (routingQuery.isError) {
    return (
      <Card data-testid="sms-routing-panel">
        <CardContent>
          <div className="space-y-3 py-4" data-testid="sms-routing-error">
            <p className="text-sm text-destructive">
              {m['settings.sms_routing.error']()} {getErrorMessage(routingQuery.error)}
            </p>
            <Button
              type="button"
              variant="outline"
              size="sm"
              data-testid="sms-routing-retry"
              onClick={() => void routingQuery.refetch()}
            >
              {m['common.retry']()}
            </Button>
          </div>
        </CardContent>
      </Card>
    )
  }

  // The editor owns an unsaved draft seeded at mount; remounting on dataUpdatedAt
  // resets it to the stored truth after save/clear invalidation, and survives tab
  // switches only because that TabsContent is force-mounted (Radix default unmount).
  return (
    <SmsRoutingEditor
      key={routingQuery.dataUpdatedAt}
      initialChannels={routingQuery.data.channels.map(toChannelDraft)}
      initialRoutes={routingQuery.data.routes.map((route) => ({
        id: route.id,
        name: route.name,
        regionsText: route.regions.join(', '),
        channelId: route.channelId,
      }))}
      canManage={canManage}
      smsStatus={smsStatus}
      phoneLoginEnabled={phoneLoginEnabled}
      onMutated={invalidateRoutingSurfaces}
    />
  )
}

interface SmsRoutingEditorProps {
  initialChannels: ChannelDraft[]
  initialRoutes: RouteDraft[]
  canManage: boolean
  smsStatus: SmsStatusResponse | null
  phoneLoginEnabled: boolean
  onMutated: () => void
}

function SmsRoutingEditor({
  initialChannels,
  initialRoutes,
  canManage,
  smsStatus,
  phoneLoginEnabled,
  onMutated,
}: SmsRoutingEditorProps) {
  const [channels, setChannels] = useState<ChannelDraft[]>(initialChannels)
  const [routes, setRoutes] = useState<RouteDraft[]>(initialRoutes)
  const [saveError, setSaveError] = useState<string | null>(null)
  const [clearDialogOpen, setClearDialogOpen] = useState(false)

  const routedMode = smsStatus?.mode === 'routed'

  const overlaps = useMemo(() => findOverlappingRegions(routes), [routes])
  const channelsInUse = useMemo(
    () => new Set(routes.map((r) => r.channelId).filter((id) => id.length > 0)),
    [routes]
  )
  const saveBlocked =
    !canManage ||
    channels.length === 0 ||
    routes.length === 0 ||
    overlaps.size > 0 ||
    // Duplicate template languages would silently collapse in the request map.
    channels.some((c) => duplicateTemplateLocales(c.templates).length > 0) ||
    channels.some(
      (c) =>
        !c.id.trim() ||
        !c.name.trim() ||
        !c.defaultTemplateId.trim() ||
        (c.provider === 'aliyun' && (!c.aliyunAccessKeyId.trim() || !c.aliyunSignName.trim())) ||
        (c.provider === 'twilio' && (!c.twilioAccountSid.trim() || !c.twilioFrom.trim()))
    ) ||
    // Every route must reference a channel that exists in this draft (the
    // server rejects orphan routes; surface the gap client-side instead).
    routes.some((r) => !r.channelId || !channels.some((c) => c.id === r.channelId))

  const saveMutation = useMutation({
    mutationFn: async () => {
      const response = await upsertSmsRoutingConfig({
        body: {
          channels: channels.map(toChannelInput),
          routes: routes.map((route) => ({
            id: route.id,
            name: route.name.trim(),
            channelId: route.channelId,
            regions: parseRegions(route.regionsText),
          })),
        },
      })
      if (response.error) throw response.error
      return response.data
    },
    onSuccess: () => {
      setSaveError(null)
      toast.success(m['settings.sms_routing.save_success']())
      onMutated()
    },
    onError: (error) => {
      setSaveError(getErrorMessage(error))
    },
  })

  const clearMutation = useMutation({
    mutationFn: async () => {
      const response = await deleteSmsRoutingConfig({})
      if (response.error) throw response.error
      return response.data
    },
    onSuccess: () => {
      setSaveError(null)
      setClearDialogOpen(false)
      toast.success(m['settings.sms_routing.clear_success']())
      onMutated()
    },
    onError: (error) => {
      setClearDialogOpen(false)
      setSaveError(getErrorMessage(error))
    },
  })

  const addChannel = () => {
    if (channels.length >= MAX_CHANNELS) return
    setChannels((prev) => [
      ...prev,
      {
        id: '',
        name: '',
        provider: 'aliyun',
        aliyunAccessKeyId: '',
        aliyunSignName: '',
        twilioAccountSid: '',
        twilioFrom: '',
        secret: '',
        hasSecret: false,
        defaultLocale: 'en',
        defaultTemplateId: '',
        templates: [],
      },
    ])
  }

  const updateChannel = (index: number, patch: Partial<ChannelDraft>) => {
    const previousId = channels[index]?.id
    setChannels((prev) => prev.map((c, i) => (i === index ? { ...c, ...patch } : c)))
    // Route drafts snapshot the channel id at add time (a fresh channel
    // snapshots ''); rebinding on id edits keeps them from stranding.
    if (patch.id !== undefined && patch.id !== previousId) {
      setRoutes((prev) =>
        prev.map((r) => (r.channelId === previousId ? { ...r, channelId: patch.id! } : r))
      )
    }
  }

  const removeChannel = (index: number) => {
    setChannels((prev) => prev.filter((_, i) => i !== index))
  }

  const addRoute = () => {
    setRoutes((prev) => [
      ...prev,
      {
        // crypto.randomUUID(): rapid double-clicks land in the same
        // millisecond, and the id doubles as the React key and the server
        // identity (duplicate ids are rejected server-side).
        id: `route-${crypto.randomUUID()}`,
        name: '',
        regionsText: '',
        channelId: channels[0]?.id ?? '',
      },
    ])
  }

  const updateRoute = (index: number, patch: Partial<RouteDraft>) => {
    setRoutes((prev) => prev.map((r, i) => (i === index ? { ...r, ...patch } : r)))
  }

  const removeRoute = (index: number) => {
    setRoutes((prev) => prev.filter((_, i) => i !== index))
  }

  return (
    <Card data-testid="sms-routing-panel">
      <CardHeader>
        <div className="flex items-center justify-between">
          <div className="space-y-1">
            <CardTitle>{m['settings.sms_routing.title']()}</CardTitle>
            <CardDescription>{m['settings.sms_routing.description']()}</CardDescription>
          </div>
          <Badge variant="outline" data-testid="sms-routing-mode-badge">
            {routedMode
              ? m['realm_config.sms.mode_routed_badge']({
                  channels: smsStatus?.channelCount ?? channels.length,
                  routes: smsStatus?.routeCount ?? routes.length,
                })
              : m['realm_config.sms.mode_legacy_badge']()}
          </Badge>
        </div>
      </CardHeader>
      <CardContent className="space-y-6">
        {!canManage && (
          <p className="text-sm text-muted-foreground" data-testid="sms-routing-readonly-note">
            {m['settings.sms_routing.readonly_note']()}
          </p>
        )}

        <div className="space-y-3" data-testid="sms-routing-channels-section">
          <div className="flex items-center justify-between">
            <h4 className="text-sm font-medium">{m['settings.sms_routing.channels_title']()}</h4>
            <Button
              type="button"
              variant="outline"
              size="sm"
              onClick={addChannel}
              disabled={!canManage || channels.length >= MAX_CHANNELS}
              data-testid="sms-routing-add-channel-button"
            >
              {m['settings.sms_routing.add_channel']()}
            </Button>
          </div>

          {channels.length === 0 && (
            <p className="text-sm text-muted-foreground" data-testid="sms-routing-empty-channels">
              {m['settings.sms_routing.empty_channels']()}
            </p>
          )}

          {channels.map((channel, index) => {
            const dupLocales = duplicateTemplateLocales(channel.templates)
            const inUse = channelsInUse.has(channel.id)
            return (
              <div
                key={index}
                className="space-y-3 rounded-md border p-4"
                data-testid={`sms-routing-channel-${index}`}
              >
                <div className="grid gap-3 md:grid-cols-2">
                  <div className="space-y-2">
                    <Label htmlFor={`sms-routing-channel-${index}-id`}>
                      {m['settings.sms_routing.channel_id_label']()}
                    </Label>
                    <Input
                      id={`sms-routing-channel-${index}-id`}
                      value={channel.id}
                      onChange={(e) => updateChannel(index, { id: e.target.value })}
                      disabled={!canManage}
                      maxLength={64}
                      placeholder="aliyun-main"
                      data-testid={`sms-routing-channel-${index}-id-input`}
                    />
                  </div>
                  <div className="space-y-2">
                    <Label htmlFor={`sms-routing-channel-${index}-name`}>
                      {m['settings.sms_routing.channel_name_label']()}
                    </Label>
                    <Input
                      id={`sms-routing-channel-${index}-name`}
                      value={channel.name}
                      onChange={(e) => updateChannel(index, { name: e.target.value })}
                      disabled={!canManage}
                      data-testid={`sms-routing-channel-${index}-name-input`}
                    />
                  </div>
                </div>

                <div className="space-y-2">
                  <Label>{m['settings.sms_routing.channel_provider_label']()}</Label>
                  <Select
                    value={channel.provider}
                    onValueChange={(value) =>
                      updateChannel(index, { provider: value as 'aliyun' | 'twilio' })
                    }
                    disabled={!canManage}
                  >
                    <SelectTrigger
                      data-testid={`sms-routing-channel-${index}-provider-select`}
                      className="max-w-[200px]"
                    >
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      <SelectItem value="aliyun">
                        {m['realm_config.sms.provider_aliyun']()}
                      </SelectItem>
                      <SelectItem value="twilio">
                        {m['realm_config.sms.provider_twilio']()}
                      </SelectItem>
                    </SelectContent>
                  </Select>
                </div>

                {channel.provider === 'aliyun' ? (
                  <div className="grid gap-3 md:grid-cols-2">
                    <div className="space-y-2">
                      <Label htmlFor={`sms-routing-channel-${index}-access-key`}>
                        {m['realm_config.sms.aliyun_access_key_id_label']()}
                      </Label>
                      <Input
                        id={`sms-routing-channel-${index}-access-key`}
                        value={channel.aliyunAccessKeyId}
                        onChange={(e) =>
                          updateChannel(index, { aliyunAccessKeyId: e.target.value })
                        }
                        disabled={!canManage}
                        placeholder="LTAI5t..."
                        data-testid={`sms-routing-channel-${index}-aliyun-access-key-id-input`}
                      />
                    </div>
                    <div className="space-y-2">
                      <Label htmlFor={`sms-routing-channel-${index}-sign-name`}>
                        {m['realm_config.sms.aliyun_sign_name_label']()}
                      </Label>
                      <Input
                        id={`sms-routing-channel-${index}-sign-name`}
                        value={channel.aliyunSignName}
                        onChange={(e) => updateChannel(index, { aliyunSignName: e.target.value })}
                        disabled={!canManage}
                        placeholder="Herald"
                        data-testid={`sms-routing-channel-${index}-aliyun-sign-name-input`}
                      />
                    </div>
                  </div>
                ) : (
                  <div className="grid gap-3 md:grid-cols-2">
                    <div className="space-y-2">
                      <Label htmlFor={`sms-routing-channel-${index}-account-sid`}>
                        {m['realm_config.sms.twilio_account_sid_label']()}
                      </Label>
                      <Input
                        id={`sms-routing-channel-${index}-account-sid`}
                        value={channel.twilioAccountSid}
                        onChange={(e) => updateChannel(index, { twilioAccountSid: e.target.value })}
                        disabled={!canManage}
                        placeholder="ACxxxxxxxx"
                        data-testid={`sms-routing-channel-${index}-twilio-account-sid-input`}
                      />
                    </div>
                    <div className="space-y-2">
                      <Label htmlFor={`sms-routing-channel-${index}-from`}>
                        {m['realm_config.sms.twilio_from_label']()}
                      </Label>
                      <Input
                        id={`sms-routing-channel-${index}-from`}
                        value={channel.twilioFrom}
                        onChange={(e) => updateChannel(index, { twilioFrom: e.target.value })}
                        disabled={!canManage}
                        placeholder="+15017122661"
                        data-testid={`sms-routing-channel-${index}-twilio-from-input`}
                      />
                    </div>
                  </div>
                )}

                <div className="space-y-2">
                  <div className="flex items-center gap-2">
                    <Label htmlFor={`sms-routing-channel-${index}-secret`}>
                      {m['settings.sms_routing.channel_secret_label']()}
                    </Label>
                    {channel.hasSecret && (
                      <Badge
                        variant="secondary"
                        data-testid={`sms-routing-channel-${index}-has-secret-badge`}
                      >
                        {m['settings.sms_routing.channel_secret_saved_badge']()}
                      </Badge>
                    )}
                  </div>
                  <PasswordInput
                    id={`sms-routing-channel-${index}-secret`}
                    value={channel.secret}
                    onChange={(e) => updateChannel(index, { secret: e.target.value })}
                    disabled={!canManage}
                    placeholder={
                      channel.hasSecret
                        ? m['settings.sms_routing.channel_secret_keep_placeholder']()
                        : undefined
                    }
                    autoComplete="new-password"
                    data-testid={`sms-routing-channel-${index}-secret-input`}
                  />
                </div>

                <div className="grid gap-3 md:grid-cols-2">
                  <div className="space-y-2">
                    <Label htmlFor={`sms-routing-channel-${index}-default-locale`}>
                      {m['settings.sms_routing.channel_default_locale_label']()}
                    </Label>
                    <Input
                      id={`sms-routing-channel-${index}-default-locale`}
                      value={channel.defaultLocale}
                      onChange={(e) => updateChannel(index, { defaultLocale: e.target.value })}
                      disabled={!canManage}
                      placeholder="en"
                      data-testid={`sms-routing-channel-${index}-default-locale-input`}
                    />
                  </div>
                  <div className="space-y-2">
                    <Label htmlFor={`sms-routing-channel-${index}-default-template`}>
                      {m['settings.sms_routing.channel_default_template_label']()}
                    </Label>
                    <Input
                      id={`sms-routing-channel-${index}-default-template`}
                      value={channel.defaultTemplateId}
                      onChange={(e) => updateChannel(index, { defaultTemplateId: e.target.value })}
                      disabled={!canManage}
                      placeholder="SMS_123456789"
                      data-testid={`sms-routing-channel-${index}-default-template-input`}
                    />
                  </div>
                </div>

                <div className="space-y-2" data-testid={`sms-routing-channel-${index}-templates`}>
                  <div className="flex items-center justify-between">
                    <Label>{m['settings.sms_routing.channel_templates_title']()}</Label>
                    <Button
                      type="button"
                      variant="ghost"
                      size="sm"
                      onClick={() =>
                        updateChannel(index, {
                          templates: [...channel.templates, { locale: '', templateId: '' }],
                        })
                      }
                      disabled={!canManage}
                      data-testid={`sms-routing-channel-${index}-add-template-button`}
                    >
                      {m['settings.sms_routing.channel_add_template']()}
                    </Button>
                  </div>
                  {channel.templates.map((template, tIndex) => (
                    <div key={tIndex} className="flex items-center gap-2">
                      <Input
                        value={template.locale}
                        onChange={(e) =>
                          updateChannel(index, {
                            templates: channel.templates.map((t, i) =>
                              i === tIndex ? { ...t, locale: e.target.value } : t
                            ),
                          })
                        }
                        disabled={!canManage}
                        placeholder={m[
                          'settings.sms_routing.channel_template_locale_placeholder'
                        ]()}
                        className="max-w-[140px]"
                        data-testid={`sms-routing-channel-${index}-template-${tIndex}-locale-input`}
                      />
                      <Input
                        value={template.templateId}
                        onChange={(e) =>
                          updateChannel(index, {
                            templates: channel.templates.map((t, i) =>
                              i === tIndex ? { ...t, templateId: e.target.value } : t
                            ),
                          })
                        }
                        disabled={!canManage}
                        placeholder={m['settings.sms_routing.channel_template_id_placeholder']()}
                        data-testid={`sms-routing-channel-${index}-template-${tIndex}-id-input`}
                      />
                      <Button
                        type="button"
                        variant="ghost"
                        size="sm"
                        onClick={() =>
                          updateChannel(index, {
                            templates: channel.templates.filter((_, i) => i !== tIndex),
                          })
                        }
                        disabled={!canManage}
                        data-testid={`sms-routing-channel-${index}-template-${tIndex}-remove-button`}
                      >
                        {m['settings.sms_routing.channel_template_remove']()}
                      </Button>
                    </div>
                  ))}
                  {dupLocales.length > 0 && (
                    <p
                      className="text-sm text-destructive"
                      data-testid={`sms-routing-channel-${index}-duplicate-locale-error`}
                    >
                      {m['settings.sms_routing.channel_duplicate_locale_error']({
                        locales: dupLocales.join(', '),
                      })}
                    </p>
                  )}
                </div>

                <div className="flex items-center justify-between">
                  {inUse && (
                    <p
                      className="text-xs text-muted-foreground"
                      data-testid={`sms-routing-channel-${index}-in-use-hint`}
                    >
                      {m['settings.sms_routing.channel_in_use_hint']()}
                    </p>
                  )}
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    onClick={() => removeChannel(index)}
                    disabled={!canManage || inUse}
                    data-testid={`sms-routing-channel-${index}-remove-button`}
                  >
                    {m['settings.sms_routing.channel_remove']()}
                  </Button>
                </div>
              </div>
            )
          })}
        </div>

        <div className="space-y-3" data-testid="sms-routing-routes-section">
          <div className="flex items-center justify-between">
            <h4 className="text-sm font-medium">{m['settings.sms_routing.routes_title']()}</h4>
            <Button
              type="button"
              variant="outline"
              size="sm"
              onClick={addRoute}
              disabled={!canManage || channels.length === 0}
              data-testid="sms-routing-add-route-button"
            >
              {m['settings.sms_routing.add_route']()}
            </Button>
          </div>

          <div
            className="rounded-md border bg-muted/40 px-3 py-2 text-sm text-muted-foreground"
            data-testid="sms-routing-whitelist-notice"
          >
            {m['settings.sms_routing.whitelist_notice']()}
          </div>

          {routes.map((route, index) => (
            <div
              key={route.id}
              className="space-y-3 rounded-md border p-4"
              data-testid={`sms-routing-route-${index}`}
            >
              <div className="grid gap-3 md:grid-cols-2">
                <div className="space-y-2">
                  <Label htmlFor={`sms-routing-route-${index}-name`}>
                    {m['settings.sms_routing.route_name_label']()}
                  </Label>
                  <Input
                    id={`sms-routing-route-${index}-name`}
                    value={route.name}
                    onChange={(e) => updateRoute(index, { name: e.target.value })}
                    disabled={!canManage}
                    data-testid={`sms-routing-route-${index}-name-input`}
                  />
                </div>
                <div className="space-y-2">
                  <Label htmlFor={`sms-routing-route-${index}-channel`}>
                    {m['settings.sms_routing.route_channel_label']()}
                  </Label>
                  <Select
                    value={route.channelId}
                    onValueChange={(value) => updateRoute(index, { channelId: value })}
                    disabled={!canManage}
                  >
                    <SelectTrigger
                      data-testid={`sms-routing-route-${index}-channel-select`}
                      className="max-w-[220px]"
                    >
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      {channels.map((channel) => (
                        <SelectItem key={channel.id || index} value={channel.id}>
                          {channel.name || channel.id}
                        </SelectItem>
                      ))}
                    </SelectContent>
                  </Select>
                </div>
              </div>

              <div className="space-y-2">
                <Label htmlFor={`sms-routing-route-${index}-regions`}>
                  {m['settings.sms_routing.route_regions_label']()}
                </Label>
                <Input
                  id={`sms-routing-route-${index}-regions`}
                  value={route.regionsText}
                  onChange={(e) => updateRoute(index, { regionsText: e.target.value })}
                  disabled={!canManage}
                  placeholder={m['settings.sms_routing.route_regions_placeholder']()}
                  data-testid={`sms-routing-route-${index}-regions-input`}
                />
                <div className="flex flex-wrap gap-1">
                  {COMMON_REGIONS.map((region) => (
                    <Button
                      key={region}
                      type="button"
                      variant="outline"
                      size="sm"
                      className="h-6 px-2 text-xs"
                      disabled={!canManage}
                      onClick={() => {
                        const regions = parseRegions(route.regionsText)
                        if (regions.includes(region)) return
                        updateRoute(index, {
                          regionsText: [...regions, region].join(', '),
                        })
                      }}
                      data-testid={`sms-routing-route-${index}-region-chip-${region}`}
                    >
                      {region}
                    </Button>
                  ))}
                </div>
              </div>

              <div className="flex justify-end">
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  onClick={() => removeRoute(index)}
                  disabled={!canManage}
                  data-testid={`sms-routing-route-${index}-remove-button`}
                >
                  {m['settings.sms_routing.route_remove']()}
                </Button>
              </div>
            </div>
          ))}

          {overlaps.size > 0 && (
            <div
              className="p-3 bg-destructive/10 border border-destructive/20 rounded text-destructive text-sm"
              data-testid="sms-routing-overlap-error"
            >
              <p>
                {m['settings.sms_routing.overlap_error']({
                  regions: [...overlaps.keys()].join(', '),
                })}
              </p>
              <ul className="mt-1 list-disc pl-5">
                {[...overlaps.entries()].map(([region, names]) => (
                  <li key={region}>{`${region}: ${names.join(', ')}`}</li>
                ))}
              </ul>
            </div>
          )}
        </div>

        {saveError && (
          <div
            className="p-3 bg-destructive/10 border border-destructive/20 rounded text-destructive text-sm"
            data-testid="sms-routing-save-error"
          >
            {saveError}
          </div>
        )}

        <div className="flex items-center justify-between">
          {routedMode ? (
            <Button
              type="button"
              variant="outline"
              onClick={() => setClearDialogOpen(true)}
              disabled={!canManage || clearMutation.isPending}
              data-testid="sms-routing-clear-button"
            >
              {m['settings.sms_routing.clear_button']()}
            </Button>
          ) : (
            <span />
          )}
          <Button
            type="button"
            onClick={() => saveMutation.mutate()}
            disabled={saveBlocked || saveMutation.isPending}
            data-testid="sms-routing-save-button"
          >
            {saveMutation.isPending
              ? m['settings.sms_routing.saving']()
              : m['settings.sms_routing.save_button']()}
          </Button>
        </div>
      </CardContent>

      <AlertDialog open={clearDialogOpen} onOpenChange={setClearDialogOpen}>
        <AlertDialogContent data-testid="sms-routing-clear-dialog">
          <AlertDialogHeader>
            <AlertDialogTitle>{m['settings.sms_routing.clear_dialog_title']()}</AlertDialogTitle>
            <AlertDialogDescription>
              {m['settings.sms_routing.clear_dialog_description']({
                guarded: phoneLoginEnabled ? m['settings.sms_routing.clear_dialog_guarded']() : '',
              })}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel data-testid="sms-routing-clear-cancel-button">
              {m['common.cancel']()}
            </AlertDialogCancel>
            <AlertDialogAction
              onClick={() => clearMutation.mutate()}
              disabled={clearMutation.isPending}
              data-testid="sms-routing-clear-confirm-button"
            >
              {m['settings.sms_routing.clear_confirm']()}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </Card>
  )
}
