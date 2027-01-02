import { LayoutGrid, User, ShieldCheck, CreditCard, Coins, History, FileText } from 'lucide-react'
import type { LucideIcon } from 'lucide-react'
import { useMemo } from 'react'
import { useQuery } from '@tanstack/react-query'
import { useRealmId } from '@/stores/auth-store'
import { userFeatureAvailabilityQueryOptions } from '@/data/query-options'
import { m } from '@/paraglide/messages'
import { realmPath, useResolvedRealmContext } from '@/lib/realm-routing'
import type { ResolvedRealmContext } from '@/lib/realm-routing'
import { canViewPurchases, isPointsEntryVisible } from '@/lib/points-entry'

export type ProfileMenuGroup = 'account' | 'billing'

export interface ProfileMenuItem {
  // Uppercase name kept stable for the profile-menu-* / profile-hub-menu-* testids.
  name: string
  group: ProfileMenuGroup
  path: string
  icon: LucideIcon
  label: () => string
  visible?: boolean
}

export interface UserFeatureVisibility {
  subscriptionVisible?: boolean
  pointsVisible?: boolean
  // Backend-created wallet exists (points visibility rule).
  hasWallet?: boolean
  // Realm has purchasable one-time packs (purchase entry, wallet-independent).
  purchaseVisible?: boolean
  invoicesVisible?: boolean
}

export const PROFILE_MENU_GROUP_ORDER: readonly ProfileMenuGroup[] = ['account', 'billing']

// Single source of the account-center menu shared by desktop sidebar and mobile hub.
export function buildProfileMenuItems(
  realmContext: ResolvedRealmContext,
  realmId: string,
  userFeatures?: UserFeatureVisibility
): ProfileMenuItem[] {
  const to = (path: string) => realmPath({ ...realmContext, realmId }, path)
  return [
    {
      name: 'Apps',
      group: 'account',
      path: to('/user/apps'),
      icon: LayoutGrid,
      label: m['eic.apps'],
    },
    {
      name: 'Profile',
      group: 'account',
      path: to('/user/profile'),
      icon: User,
      label: m['nav_profile.profile'],
    },
    {
      name: 'Security',
      group: 'account',
      path: to('/user/security'),
      icon: ShieldCheck,
      label: m['nav_profile.security'],
    },
    {
      name: 'Subscription',
      group: 'billing',
      path: to('/user/my-subscriptions'),
      icon: CreditCard,
      label: m['nav_profile.subscription'],
      // US-BI-009: follows the realm's subscription capability, not mere history records.
      visible: userFeatures?.subscriptionVisible === true,
    },
    {
      name: 'Points',
      group: 'billing',
      path: to('/user/points'),
      icon: Coins,
      label: m['nav_profile.points'],
      // Purchasable packs alone still expose the entry (cold start: first purchase creates the wallet).
      visible: isPointsEntryVisible(userFeatures),
    },
    {
      name: 'PurchaseRecords',
      group: 'billing',
      path: to('/user/subscription-history'),
      icon: History,
      label: m['nav_profile.purchase_records'],
      visible: canViewPurchases(userFeatures),
    },
    {
      name: 'Invoices',
      group: 'billing',
      path: to('/user/invoices'),
      icon: FileText,
      label: m['nav_profile.invoices'],
      visible: userFeatures?.invoicesVisible === true,
    },
  ]
}

export function useProfileMenu() {
  const realmContext = useResolvedRealmContext()
  const storeRealmId = useRealmId()
  const realmId = realmContext.realmId || storeRealmId || 'admin'
  const { data: features } = useQuery(userFeatureAvailabilityQueryOptions)
  const userFeatures = features?.user

  const menuItems = useMemo(
    () => buildProfileMenuItems(realmContext, realmId, userFeatures),
    [realmContext, realmId, userFeatures]
  )
  return { realmContext, realmId, menuItems }
}
