import { useRef, useState, type ReactNode } from 'react'
import {
  Building2,
  ChevronDown,
  FileText,
  Fingerprint,
  Globe,
  KeyRound,
  Mail,
  MessageSquare,
  Network,
  Palette,
  Plug,
  Search,
  Settings2,
  ShieldCheck,
  UserPlus,
  Users,
  X,
} from 'lucide-react'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Tabs, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { m } from '@/paraglide/messages'

function settingsGroups(isAdminRealm: boolean, enterprise: boolean) {
  return [
    {
      title: m['settings.group_realm'](),
      items: [
        {
          id: 'general',
          label: m['settings.tab_general'](),
          icon: Settings2,
          keywords: m['settings.general_realm_name_label'](),
        },
        {
          id: 'white-label',
          label: m['settings.white_label.tab_white_label'](),
          icon: Palette,
          keywords: 'logo',
        },
        {
          id: 'custom-domain',
          label: m['settings.custom_domain.tab_custom_domain'](),
          icon: Globe,
          keywords: 'DNS',
        },
        { id: 'legal', label: m['settings.legal.tab_legal'](), icon: FileText },
        ...(isAdminRealm
          ? [
              {
                id: 'platform-signup',
                label: m['settings.tab_platform_signup'](),
                icon: Building2,
                keywords: m['settings.welcome_email.title'](),
              },
            ]
          : []),
      ],
    },
    {
      title: m['settings.group_access'](),
      items: [
        {
          id: 'saml-idp',
          label: m['eic.idp'](),
          icon: KeyRound,
          keywords: 'SAML IdP SSO Metadata Certificate',
          tall: true,
        },
        { id: 'registration', label: m['settings.tab_registration'](), icon: UserPlus },
        { id: 'user-attributes', label: m['settings.tab_user_attributes'](), icon: Users },
        { id: 'totp', label: m['settings.tab_totp'](), icon: ShieldCheck, keywords: '2FA MFA' },
        {
          id: 'passkey',
          label: m['settings.tab_passkey'](),
          icon: Fingerprint,
          keywords: 'WebAuthn',
        },
        {
          id: 'providers',
          label: m['settings.tab_providers'](),
          icon: KeyRound,
          keywords: 'OAuth OIDC',
        },
        ...(enterprise
          ? [
              {
                id: 'enterprise-identity',
                label: m['enterprise_identity.title'](),
                icon: Building2,
                keywords: 'SAML SCIM LDAP',
                tall: true,
              },
            ]
          : []),
        { id: 'ldap', label: m['settings.ldap.tab'](), icon: Network },
        { id: 'external-mcp', label: m['settings.external_mcp.tab_external_mcp'](), icon: Plug },
      ],
    },
    {
      title: m['settings.group_messages'](),
      items: [
        {
          id: 'email',
          label: m['settings.tab_email'](),
          icon: Mail,
          keywords: `SMTP OTP ${m['settings.email_templates.title']()} ${m['realm_config.email_otp_title']()}`,
        },
        {
          id: 'sms',
          label: m['settings.tab_sms'](),
          icon: MessageSquare,
          keywords: `SMS ${m['settings.sms_routing.title']()}`,
        },
      ],
    },
  ]
}

export function SettingsNavigation({
  active,
  onChange,
  isAdminRealm,
  enterprise = false,
  children,
}: {
  active: string
  onChange: (id: string) => void
  isAdminRealm: boolean
  enterprise?: boolean
  children: ReactNode
}) {
  const [query, setQuery] = useState('')
  const [open, setOpen] = useState(false)
  const toggle = useRef<HTMLButtonElement>(null)
  const search = useRef<HTMLInputElement>(null)
  const top = useRef<HTMLDivElement>(null)
  const groups = settingsGroups(isAdminRealm, enterprise)
  const current =
    groups.flatMap((group) => group.items).find((item) => item.id === active) ?? groups[0].items[0]
  const term = query.trim().toLowerCase()
  const results = !term
    ? groups
    : groups
        .map(({ title, items }) => ({
          title,
          items: items.filter((item) =>
            [title, item.label, item.keywords].some((value) => value?.toLowerCase().includes(term))
          ),
        }))
        .filter((group) => group.items.length)

  function closeMenu() {
    setQuery('')
    if (open) {
      setOpen(false)
      toggle.current?.focus()
    }
  }

  return (
    <Tabs
      ref={top}
      orientation="vertical"
      activationMode="manual"
      value={current.id}
      onValueChange={(id) => {
        onChange(id)
        closeMenu()
        const main = top.current?.closest('main')
        if (main) main.scrollTop = 0
      }}
      className="grid items-start gap-4 lg:grid-cols-[15rem_minmax(0,1fr)] lg:gap-6"
    >
      <div
        className="rounded-lg border bg-card shadow-sm lg:sticky lg:top-0 lg:max-h-[calc(100dvh-7rem)] lg:overflow-y-auto"
        onKeyDown={(event) => {
          if (event.key === 'Escape') closeMenu()
        }}
      >
        <Button
          ref={toggle}
          type="button"
          variant="ghost"
          aria-expanded={open}
          className="h-11 w-full justify-start lg:hidden"
          onClick={() => (open ? closeMenu() : setOpen(true))}
        >
          <current.icon />
          {current.label}
          <ChevronDown className="ml-auto" />
        </Button>
        <div className={open ? 'p-3' : 'hidden p-3 lg:block'}>
          <div className="relative">
            <Search
              aria-hidden
              className="pointer-events-none absolute left-2.5 top-2 size-4 text-muted-foreground"
            />
            <Input
              ref={search}
              role="searchbox"
              aria-label={m['settings.search']()}
              placeholder={m['settings.search']()}
              className="px-8"
              value={query}
              onChange={(event) => setQuery(event.target.value)}
            />
            {query && (
              <Button
                type="button"
                variant="ghost"
                size="icon-sm"
                className="absolute right-0.5 top-0.5"
                aria-label={m['settings.clear_search']()}
                onClick={() => {
                  setQuery('')
                  search.current?.focus()
                }}
              >
                <X />
              </Button>
            )}
          </div>
          {results.length === 0 && (
            <p role="status" className="py-5 text-center text-sm text-muted-foreground">
              {m['settings.no_matches']()}
            </p>
          )}
          <TabsList
            aria-label={m['settings.page_title']()}
            className="flex h-auto flex-col items-stretch divide-y bg-transparent p-0"
          >
            {results.map((group) => (
              <div key={group.title} className="space-y-0.5 py-3 last:pb-0">
                <div className="px-2 pb-1 text-xs font-semibold text-muted-foreground">
                  {group.title}
                </div>
                {group.items.map(({ id, label, icon: Icon, tall }) => (
                  <TabsTrigger
                    key={id}
                    value={id}
                    style={tall ? { minHeight: 44 } : undefined}
                    data-testid={id + '-tab'}
                    onClick={closeMenu}
                    className="relative min-h-8 w-full justify-start gap-2.5 whitespace-normal rounded-lg px-2 text-left hover:bg-muted hover:text-foreground data-[state=active]:bg-muted data-[state=active]:font-semibold data-[state=active]:shadow-none data-[state=active]:before:absolute data-[state=active]:before:left-0 data-[state=active]:before:h-4 data-[state=active]:before:w-0.5 data-[state=active]:before:bg-gold-rich"
                  >
                    <Icon aria-hidden className="size-4 shrink-0" />
                    {label}
                  </TabsTrigger>
                ))}
              </div>
            ))}
          </TabsList>
        </div>
      </div>
      <div className="min-w-0 [&>div[role=tabpanel]]:mt-0">{children}</div>
    </Tabs>
  )
}
