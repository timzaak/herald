import { createFileRoute, redirect } from '@tanstack/react-router'
import { UserDetailPage } from '@/components/users/user-detail-page'
import { useAuthStore } from '@/stores/auth-store'

export const Route = createFileRoute('/$realmId/manage/users/$userId')({
  component: UserDetailPage,
  loader: ({ params }) => {
    const urlRealmId = params.realmId
    const authRealmId = useAuthStore.getState().realmId

    // Prevent cross-realm access: redirect user to their authenticated realm
    if (authRealmId && urlRealmId !== authRealmId) {
      console.warn(
        `[User detail loader] Cross-realm access blocked - URL: ${urlRealmId}, Auth: ${authRealmId}`
      )
      throw redirect({
        to: '/$realmId/manage/users',
        params: { realmId: authRealmId },
      })
    }

    return { urlRealmId }
  },
})
