import { useState, useMemo, useCallback } from 'react'
import { Link } from '@tanstack/react-router'
import {
  LayoutDashboard,
  Users,
  Shield,
  Settings,
  Globe,
  Key,
  ChevronDown,
  Briefcase,
  CreditCard,
  History,
  FileText,
  ScrollText,
  BarChart3,
  Webhook,
} from 'lucide-react'
import { useQuery } from '@tanstack/react-query'
import { useAuth } from '@/hooks/use-auth'
import { useRealmId } from '@/stores/auth-store'
import { PERMISSION } from '@/lib/constants/auth-constants'
import { APP_VERSION, BRAND_NAME, GITHUB_REPO_URL } from '@/lib/constants'
import { realmQueryOptions, featureAvailabilityQueryOptions } from '@/data/query-options'
import { filterByPermission } from '@/lib/utils/filter-by-permission'
import { m } from '@/paraglide/messages'
import { LanguageSwitcher } from '@/components/shared/language-switcher'
import { SidebarMenuLabel } from '@/components/shared/sidebar-menu-label'
import {
  SIDEBAR_ITEM_ACTIVE_CLASS,
  SIDEBAR_ITEM_ICON_CLASS,
  sidebarItemClassName,
} from '@/components/shared/sidebar-item-styles'
import type { LucideIcon } from 'lucide-react'
import { useLocation } from '@tanstack/react-router'
import { realmPath, resolvedRealmFromPath } from '@/lib/realm-routing'

// lucide-react 1.x removed brand icons; inline the GitHub mark (octicons, MIT).
function GithubIcon({ className }: { className?: string }) {
  return (
    <svg className={className} viewBox="0 0 16 16" fill="currentColor" aria-hidden="true">
      <path d="M8 0C3.58 0 0 3.58 0 8c0 3.54 2.29 6.53 5.47 7.59.4.07.55-.17.55-.38 0-.19-.01-.82-.01-1.49-2.01.37-2.53-.49-2.69-.94-.09-.23-.48-.94-.82-1.13-.28-.15-.68-.52-.01-.53.63-.01 1.08.58 1.23.82.72 1.21 1.87.87 2.33.66.07-.52.28-.87.51-1.07-1.78-.2-3.64-.89-3.64-3.95 0-.87.31-1.59.82-2.15-.08-.2-.36-1.02.08-2.12 0 0 .67-.21 2.2.82.64-.18 1.32-.27 2-.27s1.36.09 2 .27c1.53-1.04 2.2-.82 2.2-.82.44 1.1.16 1.92.08 2.12.51.56.82 1.27.82 2.15 0 3.07-1.87 3.75-3.65 3.95.29.25.54.73.54 1.48 0 1.07-.01 1.93-.01 2.2 0 .21.15.46.55.38A8.01 8.01 0 0 0 16 8c0-4.42-3.58-8-8-8Z" />
    </svg>
  )
}

interface MenuItem {
  id: string
  name: string
  path?: string
  matchPaths?: string[]
  icon: LucideIcon
  permission: string | string[] | null
  visible?: boolean
  children?: MenuItem[]
}

export function Sidebar({ onNavigate }: { onNavigate?: () => void }) {
  const storeRealmId = useRealmId()
  const location = useLocation()
  const realmContext = resolvedRealmFromPath(location.pathname)
  const realmId = realmContext.realmId || storeRealmId || 'admin'
  const customDomainPath = useCallback(
    (path: string) => realmPath({ ...realmContext, realmId }, path),
    [realmContext, realmId]
  )
  const { permissions } = useAuth()
  const { data: realm } = useQuery(realmQueryOptions(realmId))
  const { data: features } = useQuery(featureAvailabilityQueryOptions(realmId))
  const [openMenus, setOpenMenus] = useState<Set<string>>(new Set(['Authorization']))
  const adminFeatures = features?.admin

  const getNavLabel = useCallback((id: string): string => {
    const map: Record<string, () => string> = {
      dashboard: m['nav.dashboard'],
      realms: m['nav.realms'],
      clients: m['nav.clients'],
      webhooks: m['nav.webhooks'],
      users: m['nav.users'],
      'employee-groups': m['eic.groups'],
      authorization: m['nav.authorization'],
      'roles-permissions': m['nav.roles_permissions'],
      permissions: m['nav.permissions'],
      roles: m['nav.roles'],
      'api-keys': m['nav.api_keys'],
      'products-payments': m['nav.products_payments'],
      'payment-providers': m['nav.payment_providers'],
      'subscription-plans': m['nav.subscription_plans'],
      'entitlement-mappings': m['nav.entitlement_mappings'],
      'points-registration-rules': m['nav.points_registration_rules'],
      'credit-buckets': m['nav.credit_buckets'],
      transactions: m['nav.transactions'],
      orders: m['orders.title'],
      invoices: m['nav.invoices'],
      'subscription-history': m['nav.subscription_history'],
      'points-wallets': m['nav.points_wallets'],
      statistics: m['nav.statistics'],
      'audit-log': m['nav.audit_log'],
      settings: m['nav.settings'],
    }
    return map[id]?.() ?? id
  }, [])

  const toggleMenu = useCallback((name: string) => {
    setOpenMenus((prev) => {
      const next = new Set(prev)
      if (next.has(name)) {
        next.delete(name)
      } else {
        next.add(name)
      }
      return next
    })
  }, [])

  const menuItems: MenuItem[] = useMemo(
    () => [
      {
        id: 'dashboard',
        name: 'Dashboard',
        path: customDomainPath('/manage'),
        icon: LayoutDashboard,
        permission: PERMISSION.DASHBOARD_VIEW,
      },
      {
        id: 'realms',
        name: 'Realms',
        path: customDomainPath('/manage/realms'),
        icon: Globe,
        permission: PERMISSION.REALM_VIEW,
      },
      {
        id: 'clients',
        name: 'Clients',
        path: customDomainPath('/manage/client-apps'),
        icon: Briefcase,
        permission: PERMISSION.CLIENTS_VIEW,
      },
      {
        id: 'webhooks',
        name: 'Webhooks',
        path: customDomainPath('/manage/webhooks'),
        icon: Webhook,
        permission: PERMISSION.WEBHOOKS_VIEW,
      },
      {
        id: 'users',
        name: 'Users',
        path: customDomainPath('/manage/users'),
        icon: Users,
        permission: PERMISSION.USERS_VIEW,
      },
      {
        id: 'employee-groups',
        name: 'Employee groups',
        path: customDomainPath('/manage/employee-groups'),
        icon: Users,
        permission: PERMISSION.USERS_VIEW,
      },
      {
        id: 'authorization',
        name: 'Authorization',
        icon: Shield,
        permission: null,
        children: [
          {
            id: 'roles-permissions',
            name: 'Roles & Permissions',
            path: customDomainPath('/manage/roles'),
            matchPaths: [customDomainPath('/manage/permissions')],
            icon: Shield,
            permission: [PERMISSION.ROLES_VIEW, PERMISSION.PERMISSIONS_VIEW],
          },
          {
            id: 'api-keys',
            name: 'API Keys',
            path: customDomainPath('/manage/api-keys'),
            icon: Key,
            permission: PERMISSION.API_KEYS_VIEW,
          },
        ],
      },
      {
        id: 'products-payments',
        name: 'Products & Payments',
        icon: Briefcase,
        permission: null,
        children: [
          {
            id: 'payment-providers',
            name: 'Payment Providers',
            path: customDomainPath('/manage/billing/payment-providers'),
            icon: CreditCard,
            permission: PERMISSION.BILLING_VIEW,
            visible: adminFeatures?.billingConfigVisible ?? true,
          },
          {
            id: 'entitlement-mappings',
            name: 'Entitlement Mappings',
            path: customDomainPath('/manage/billing/entitlement-mappings'),
            icon: CreditCard,
            permission: PERMISSION.BILLING_VIEW,
            visible: adminFeatures?.entitlementMappingsVisible ?? true,
          },
          {
            id: 'points-registration-rules',
            name: 'Registration Rules',
            path: customDomainPath('/manage/points/registration-rules'),
            icon: Settings,
            permission: PERMISSION.POINTS_VIEW,
            visible: adminFeatures?.pointsVisible ?? true,
          },
          {
            id: 'credit-buckets',
            name: 'Credit Buckets',
            path: customDomainPath('/manage/billing/credit-buckets'),
            icon: CreditCard,
            permission: PERMISSION.POINTS_VIEW,
            visible: adminFeatures?.pointsVisible ?? true,
          },
        ],
      },
      {
        id: 'transactions',
        name: 'Transactions',
        icon: FileText,
        permission: null,
        children: [
          {
            id: 'orders',
            name: 'Payment Orders',
            path: customDomainPath('/manage/billing/orders'),
            icon: CreditCard,
            permission: PERMISSION.BILLING_VIEW,
            visible: adminFeatures?.billingVisible ?? true,
          },
          {
            id: 'invoices',
            name: 'Invoices',
            path: customDomainPath('/manage/billing/invoices'),
            icon: FileText,
            permission: PERMISSION.BILLING_VIEW,
            visible: adminFeatures?.invoicesVisible ?? true,
          },
          {
            id: 'subscription-history',
            name: 'Subscription History',
            path: customDomainPath('/manage/subscription-history'),
            icon: History,
            permission: PERMISSION.BILLING_VIEW,
            visible: adminFeatures?.subscriptionHistoryVisible ?? true,
          },
          {
            id: 'points-wallets',
            name: 'Points Wallets',
            path: customDomainPath('/manage/points/wallets'),
            icon: Users,
            permission: PERMISSION.POINTS_VIEW,
            visible: adminFeatures?.pointsVisible ?? true,
          },
          {
            id: 'statistics',
            name: 'Statistics',
            path: customDomainPath('/manage/billing/statistics'),
            icon: BarChart3,
            permission: [PERMISSION.BILLING_VIEW, PERMISSION.POINTS_VIEW],
          },
        ],
      },
      {
        id: 'audit-log',
        name: 'Audit Log',
        path: customDomainPath('/manage/audit'),
        icon: ScrollText,
        permission: PERMISSION.AUDIT_VIEW,
      },
      {
        id: 'settings',
        name: 'Settings',
        path: customDomainPath('/manage/settings'),
        icon: Settings,
        permission: PERMISSION.SETTINGS_VIEW,
      },
    ],
    [adminFeatures, customDomainPath]
  )

  const filteredMenuItems = useMemo(
    () => filterByPermission(menuItems, permissions, realmId),
    [menuItems, permissions, realmId]
  )

  const renderMenuItem = (item: MenuItem, level: number = 0) => {
    const hasChildren = item.children && item.children.length > 0
    const isOpen = openMenus.has(item.name)
    const Icon = item.icon
    const label = getNavLabel(item.id)

    if (item.visible === false) {
      return null
    }

    const visibleChildren = hasChildren
      ? item.children!.filter((child) => child.visible !== false)
      : []

    if (hasChildren && visibleChildren.length === 0) {
      return null
    }

    const paddingLeft = level > 0 ? 'pl-12 pr-4' : 'px-4'

    return (
      <div key={item.name}>
        {!hasChildren && item.path ? (
          <Link
            to={item.path}
            onClick={onNavigate}
            className={sidebarItemClassName(
              Boolean(item.matchPaths?.includes(location.pathname.split('?')[0])),
              paddingLeft
            )}
            activeProps={{ className: SIDEBAR_ITEM_ACTIVE_CLASS }}
            activeOptions={{ exact: true }}
            data-testid={`sidebar-menu-${item.name.toLowerCase().replace(/\s+/g, '-')}`}
          >
            <Icon className={SIDEBAR_ITEM_ICON_CLASS} />
            <SidebarMenuLabel label={label} className="truncate" />
          </Link>
        ) : (
          <button
            type="button"
            onClick={() => hasChildren && toggleMenu(item.name)}
            className={`group flex w-full items-center gap-3 rounded-lg py-2.5 text-left text-sm font-medium text-sidebar-foreground/60 cursor-pointer transition-all duration-150 hover:bg-sidebar-accent hover:text-sidebar-foreground/90 px-4`}
            data-testid={`sidebar-menu-${item.name.toLowerCase().replace(/\s+/g, '-')}`}
            aria-expanded={hasChildren ? isOpen : undefined}
          >
            <Icon className={SIDEBAR_ITEM_ICON_CLASS} />
            <SidebarMenuLabel label={label} className="flex-1 truncate" />
            {hasChildren && (
              <ChevronDown
                className={`size-4 shrink-0 text-sidebar-foreground/40 transition-transform duration-200 ${isOpen ? 'rotate-0' : '-rotate-90'}`}
              />
            )}
          </button>
        )}

        {hasChildren && isOpen && (
          <div
            className="mt-0.5 space-y-px"
            data-testid={`sidebar-submenu-${item.name.toLowerCase().replace(/\s+/g, '-')}`}
          >
            {visibleChildren.map((child) => renderMenuItem(child, level + 1))}
          </div>
        )}
      </div>
    )
  }

  return (
    <div
      className="flex h-full min-h-0 w-64 flex-col bg-sidebar border-r border-sidebar-border"
      data-testid="admin-sidebar"
    >
      <div className="shrink-0 px-5 pt-6 pb-4">
        <h1 className="font-display text-xl font-light uppercase tracking-[0.18em] text-sidebar-foreground">
          {BRAND_NAME}
        </h1>
        <p className="mt-1 text-[11px] font-medium uppercase tracking-[0.1em] text-instrument-muted">
          {realm?.name ?? realmId}
        </p>
      </div>

      <div className="mx-4 mb-3 h-px bg-sidebar-border" />

      <nav
        className="sidebar-scroll min-h-0 flex-1 overflow-y-auto px-2 pb-4"
        data-testid="sidebar-nav"
      >
        <div className="space-y-0.5">{filteredMenuItems.map((item) => renderMenuItem(item))}</div>
      </nav>

      <div className="mx-4 mb-2 h-px bg-sidebar-border" />
      <div className="px-4 pb-4">
        <LanguageSwitcher />
        <div className="mt-2 flex items-center justify-between" data-testid="sidebar-footer-meta">
          <span
            className="text-xs font-medium text-sidebar-foreground/40"
            data-testid="sidebar-version"
          >
            v{APP_VERSION}
          </span>
          <a
            href={GITHUB_REPO_URL}
            target="_blank"
            rel="noopener noreferrer"
            aria-label={m['nav.github_repo']()}
            className="inline-flex items-center rounded-md text-sidebar-foreground/40 transition-colors hover:text-sidebar-foreground"
            data-testid="sidebar-github-link"
          >
            <GithubIcon className="size-3.5" />
          </a>
        </div>
      </div>
    </div>
  )
}
