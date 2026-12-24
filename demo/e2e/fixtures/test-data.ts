
export { REALM_ADMINS, DEMO_USERS } from '../helpers/auth'

import { REALM_ADMINS } from '../helpers/auth'

// Opt-in: only runs when verifyTestEnvironment is called with validateDataIntegrity: true.
export const TEST_INTEGRITY_SPECS = {
  adminRealm: {
    realms: [
      {
        realmId: 'admin',
        expectedName: 'Admin',
      },
    ],
    users: [
      {
        email: 'admin@cas.com',
        realmId: 'admin',
        expectedNickname: 'admin',
        expectedStatus: 1, // normal
        expectedRoles: ['realm-admin'],
      },
    ],
    requiredRoles: [
      {
        roleName: 'realm-admin',
        realmId: 'admin',
      },
      {
        roleName: 'user',
        realmId: 'admin',
      },
    ],
  },

  realm1: {
    realms: [
      {
        realmId: 'realm1',
        expectedName: 'Realm 1',
      },
    ],
    users: [
      {
        email: 'realm1-admin@test.com',
        realmId: 'realm1',
        expectedRoles: ['realm-admin'],
      },
    ],
    requiredRoles: [
      {
        roleName: 'realm-admin',
        realmId: 'realm1',
      },
    ],
  },

  realm2: {
    realms: [
      {
        realmId: 'realm2',
        expectedName: 'Realm 2',
      },
    ],
    users: [
      {
        email: 'realm2-admin@test.com',
        realmId: 'realm2',
        expectedRoles: ['realm-admin'],
      },
    ],
    requiredRoles: [
      {
        roleName: 'realm-admin',
        realmId: 'realm2',
      },
    ],
  },
}

export type {
  DataIntegritySpec,
  RealmValidationSpec,
  RoleValidationSpec,
  UserValidationSpec,
  VerifyEnvironmentOptions,
} from '../helpers/environment-setup'

export interface TestAccount {
  email: string
  password: string
  realmId: string
}

export interface TestRealm {
  id: string
  name: string
  adminEmail: string
}

export const TEST_REALMS: Record<string, TestRealm> = {
  admin: {
    id: 'admin',
    name: 'Admin',
    adminEmail: 'admin@cas.com',
  },
  realm1: {
    id: 'realm1',
    name: 'Realm 1',
    adminEmail: 'realm1-admin@test.com',
  },
  realm2: {
    id: 'realm2',
    name: 'Realm 2',
    adminEmail: 'realm2-admin@test.com',
  },
}

export const TEST_ROLES = {
  USER: 'user',
  ADMIN: 'admin',
  REALM_ADMIN: 'realm-admin',
} as const

export function generateTestUser(options?: {
  email?: string
  password?: string
  nickname?: string
  realmId?: string
}): TestAccount & { nickname: string } {
  const timestamp = Date.now()
  const random = Math.floor(Math.random() * 1000)

  return {
    email: options?.email || `test-user-${timestamp}-${random}@demo.com`,
    password: options?.password || 'password123',
    nickname: options?.nickname || `Test User ${timestamp}`,
    realmId: options?.realmId || 'admin',
  }
}
