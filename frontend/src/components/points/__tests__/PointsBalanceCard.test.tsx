import { describe, it, expect } from 'vitest'
import { render, screen } from '@testing-library/react'
import { PointsBalanceCard } from '../PointsBalanceCard'
import type { DerivedBucketCard } from '../user-points-view'

function makeCard(overrides: Partial<DerivedBucketCard> = {}): DerivedBucketCard {
  return {
    bucketId: 'bucket-1',
    name: 'Default Bucket',
    enabled: true,
    bucketTotal: 5000,
    balancesByType: {
      subscription: 0,
      topup: 0,
      registration: 0,
      freePeriodic: 0,
      granted: 0,
    },
    quotaWindows: undefined,
    spendableFromQuota: undefined,
    spendableFromPool: 0,
    expiresAt: null,
    ...overrides,
  }
}

describe('PointsBalanceCard', () => {
  describe('rendering', () => {
    it('GIVEN a bucket with a pool balance WHEN rendering THEN should display the formatted pool total (spendableFromPool), not bucketTotal', () => {
      // FE-D04: bucketTotal is deliberately 9999 vs pool 5000 to pin that the card ignores bucketTotal.
      render(<PointsBalanceCard card={makeCard({ bucketTotal: 9999, spendableFromPool: 5000 })} />)

      const total = screen.getByTestId('points-balance-total-bucket-1')
      expect(total).toBeInTheDocument()
      expect(total).toHaveTextContent('5,000')
    })

    it('GIVEN a bucket without a bucketId WHEN rendering THEN should use the generic card testid', () => {
      render(<PointsBalanceCard card={makeCard({ bucketId: '' })} />)

      expect(screen.getByTestId('points-balance-card')).toBeInTheDocument()
    })
  })

  describe('per-type balances', () => {
    it('GIVEN non-zero pool balances WHEN rendering THEN shows a badge per non-zero pool type (topup/registration/granted) and never renders subscription/freePeriodic', () => {
      // FE-D04: subscription/freePeriodic are quota-window concerns; seeded non-zero to pin they are dropped here.
      render(
        <PointsBalanceCard
          card={makeCard({
            balancesByType: {
              subscription: 3000,
              topup: 1200,
              registration: 0,
              freePeriodic: 700,
              granted: 50,
            },
          })}
        />
      )

      // Pool types with non-zero balances render.
      expect(screen.getByTestId('points-balance-type-bucket-1-topup')).toBeInTheDocument()
      expect(screen.getByTestId('points-balance-type-bucket-1-granted')).toBeInTheDocument()
      expect(
        screen.queryByTestId('points-balance-type-bucket-1-registration')
      ).not.toBeInTheDocument()
      expect(
        screen.queryByTestId('points-balance-type-bucket-1-subscription')
      ).not.toBeInTheDocument()
      expect(
        screen.queryByTestId('points-balance-type-bucket-1-freePeriodic')
      ).not.toBeInTheDocument()
    })
  })

  describe('disabled state', () => {
    it('GIVEN an enabled bucket WHEN rendering THEN should not show the disabled badge', () => {
      render(<PointsBalanceCard card={makeCard({ enabled: true })} />)

      expect(screen.queryByTestId('points-balance-card-disabled-bucket-1')).not.toBeInTheDocument()
    })

    it('GIVEN a disabled bucket WHEN rendering THEN should show the disabled badge', () => {
      render(<PointsBalanceCard card={makeCard({ enabled: false })} />)

      expect(screen.getByTestId('points-balance-card-disabled-bucket-1')).toBeInTheDocument()
    })
  })

  describe('pool expiry', () => {
    it('GIVEN a permanent-only pool (expiresAt null) WHEN rendering THEN shows the no-expiry label, not a date', () => {
      // points.md §4.1: null expires_at means 长期有效, never a blank or guessed date.
      render(<PointsBalanceCard card={makeCard({ expiresAt: null })} />)

      const expiry = screen.getByTestId('points-balance-expiry-bucket-1')
      expect(expiry).toHaveTextContent(/no expiry/i)
      expect(expiry).not.toHaveTextContent(/19|20\d{2}/)
    })

    it('GIVEN a pool with an expiring tranche WHEN rendering THEN shows the earliest expiry date', () => {
      // US-PU-004: wallet face shows MIN(expires_at) over available pool rows.
      render(<PointsBalanceCard card={makeCard({ expiresAt: '2026-04-15T00:00:00Z' })} />)

      expect(screen.getByTestId('points-balance-expiry-bucket-1')).toHaveTextContent(/2026/)
    })
  })

  describe('loading state', () => {
    it('GIVEN loading is true WHEN rendering THEN should show the skeleton and no balance', () => {
      render(<PointsBalanceCard card={makeCard()} loading />)

      expect(screen.getByTestId('points-balance-card')).toBeInTheDocument()
      expect(screen.queryByTestId('points-balance-total-bucket-1')).not.toBeInTheDocument()
    })
  })
})
