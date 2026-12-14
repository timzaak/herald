/**
 * Test fixture for the `UserResponse` rows consumed by the users table and
 * its column/gating tests. Centralized so a required field added to
 * `UserResponse` (e.g. the new `roles`) only updates one factory instead of
 * one per test file.
 */
import type { UserResponse } from '@/lib/api-generated'

export function makeUserResponse(overrides: Partial<UserResponse> = {}): UserResponse {
  return {
    id: 'u-1',
    email: 'alice@example.com',
    nickname: 'Alice',
    status: 'normal',
    realmId: 'r1',
    createdAt: '2026-07-01T09:00:00Z',
    roles: [],
    ...overrides,
  }
}
