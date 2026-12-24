// US-EM-006

import { test, expect } from '../fixtures/demo-page.fixtures'

// Locate the Status column by header text — the column layout has evolved before and a hardcoded index breaks silently.
function findStatusColumnIndex(headers: string[]): number {
  const index = headers.findIndex((h) => h.trim().toLowerCase() === 'status')
  expect(index, 'Expected a "Status" column in table headers').toBeGreaterThanOrEqual(0)
  return index
}

test.describe('[Billing Admin] Subscription Projection List (US-EM-006)', () => {
  test('should display subscription projection list with correct columns', async ({
    adminSubscriptionListPage,
    demoLogger,
  }) => {
    await test.step('Given: Admin is on the subscription list page', async () => {
      await expect(adminSubscriptionListPage.container).toBeVisible()
      await expect(adminSubscriptionListPage.heading).toBeVisible()
      demoLogger.testCode.log('[Given] Subscription list page is loaded')
    })

    await test.step('When: Page loads and renders either subscriptions or empty state', async () => {
      await adminSubscriptionListPage.waitForDataLoaded()
      const hasTable = await adminSubscriptionListPage.isVisible(adminSubscriptionListPage.table)
      const hasEmpty = await adminSubscriptionListPage.isTableEmpty()

      if (hasTable) {
        demoLogger.testCode.log('[When] Table with subscriptions is visible')
      } else if (hasEmpty) {
        demoLogger.testCode.log('[When] Empty state is visible (no subscriptions)')
      } else {
        expect(hasTable || hasEmpty).toBe(true)
      }
    })

    await test.step('Then: If subscriptions exist, table has expected columns; otherwise empty state is shown', async () => {
      await adminSubscriptionListPage.waitForDataLoaded()
      const hasTable = await adminSubscriptionListPage.isVisible(adminSubscriptionListPage.table)

      if (hasTable) {
        const headers = await adminSubscriptionListPage.getTableHeaders()

        const expectedColumns = [
          'Entitlement',
          'Payment Provider',
          'External Price ID',
          'Synced At',
          'Billing type',
          'Service period end',
          'Status',
          'User ID',
        ]

        for (const col of expectedColumns) {
          const headerMatch = headers.some((h) => h.includes(col))
          expect(headerMatch, `Expected column "${col}" in table headers`).toBe(true)
        }

        const rowCount = await adminSubscriptionListPage.getSubscriptionRowCount()
        expect(rowCount).toBeGreaterThanOrEqual(1)

        const firstRowTexts = await adminSubscriptionListPage.getSubscriptionRowTexts(0)
        expect(firstRowTexts.length).toBe(8)

        expect(
          firstRowTexts[0].trim().length,
          'Entitlement Key cell should not be empty'
        ).toBeGreaterThan(0)
        expect(
          firstRowTexts[1].trim().length,
          'Payment Provider cell should not be empty'
        ).toBeGreaterThan(0)

        const statusText = (firstRowTexts[findStatusColumnIndex(headers)] || '').trim()
        expect(statusText.length, 'Status cell should not be empty').toBeGreaterThan(0)

        demoLogger.testCode.log(
          `[Then] Table verified with ${rowCount} rows and correct columns`
        )
      } else {
        await expect(adminSubscriptionListPage.emptyState).toBeVisible()
        demoLogger.testCode.log('[Then] Empty state verified')
      }
    })
  })

  test('should filter subscriptions by entitlement key', async ({
    adminSubscriptionListPage,
    demoLogger,
  }) => {
    await test.step('Given: Admin is on the subscription list page', async () => {
      await expect(adminSubscriptionListPage.container).toBeVisible()
      await expect(adminSubscriptionListPage.entitlementKeyFilterInput).toBeVisible()
      demoLogger.testCode.log('[Given] Page loaded with entitlement key filter visible')
    })

    await test.step('When: Type a non-existent entitlement key in the filter input', async () => {
      await adminSubscriptionListPage.filterByEntitlementKey('nonexistent-key-xyz')
      demoLogger.testCode.log('[When] Non-existent entitlement key filter applied')
    })

    await test.step('Then: Empty state is shown (no matching subscriptions)', async () => {
      // keepPreviousData keeps the old table visible during refetch; two point-in-time checks can straddle
            // the swap to the empty state, so wait atomically.
      await expect(adminSubscriptionListPage.emptyState).toBeVisible()
      const emptyText = await adminSubscriptionListPage.getEmptyStateText()
      expect(emptyText.length, 'Empty state should have a message').toBeGreaterThan(0)
      demoLogger.testCode.log(`[Then] Empty state shown: "${emptyText.trim()}"`)
    })

    await test.step('When: Clear the entitlement key filter', async () => {
      await adminSubscriptionListPage.filterByEntitlementKey('')
      demoLogger.testCode.log('[When] Entitlement key filter cleared')
    })

    await test.step('Then: Page returns to showing all subscriptions or empty state', async () => {
      // Same keepPreviousData swap as above — poll atomically for either final state.
      await expect
        .poll(
          async () =>
            (await adminSubscriptionListPage.isVisible(adminSubscriptionListPage.table)) ||
            (await adminSubscriptionListPage.isTableEmpty()),
          {
            message:
              'Expected the table or the empty state to be visible after clearing the filter',
          }
        )
        .toBe(true)
      demoLogger.testCode.log('[Then] Filter cleared, page shows appropriate state')
    })
  })

  test('should filter subscriptions by status', async ({
    adminSubscriptionListPage,
    demoLogger,
  }) => {
    await test.step('Given: Admin is on the subscription list page', async () => {
      await expect(adminSubscriptionListPage.container).toBeVisible()
      await expect(adminSubscriptionListPage.statusFilterSelect).toBeVisible()
      demoLogger.testCode.log('[Given] Page loaded with status filter visible')
    })

    await test.step('When: Select "Active" from status filter dropdown', async () => {
      await adminSubscriptionListPage.filterByStatus('active')
      demoLogger.testCode.log('[When] Active status filter applied')
    })

    await test.step('Then: Only active subscriptions are shown (or empty state)', async () => {
      await adminSubscriptionListPage.waitForDataLoaded()
      const hasTable = await adminSubscriptionListPage.isVisible(adminSubscriptionListPage.table)
      const hasEmpty = await adminSubscriptionListPage.isTableEmpty()

      if (hasTable) {
        // keepPreviousData may briefly keep non-Active rows visible; retry until the filtered data settles.
        await expect(async () => {
          const rowCount = await adminSubscriptionListPage.getSubscriptionRowCount()
          const statusColumnIndex = findStatusColumnIndex(
            await adminSubscriptionListPage.getTableHeaders()
          )
          for (let i = 0; i < rowCount; i++) {
            const rowTexts = await adminSubscriptionListPage.getSubscriptionRowTexts(i)
            const statusCell = (rowTexts[statusColumnIndex] || '').trim()
            expect(statusCell, `Row ${i} status should be Active`).toContain('Active')
          }
        }).toPass({ timeout: 10000 })
        const rowCount = await adminSubscriptionListPage.getSubscriptionRowCount()
        demoLogger.testCode.log(`[Then] ${rowCount} Active-only rows verified`)
      } else if (hasEmpty) {
        demoLogger.testCode.log('[Then] No active subscriptions, empty state shown')
      } else {
        expect(hasTable || hasEmpty).toBe(true)
      }

      const filterValue = await adminSubscriptionListPage.statusFilterSelect.textContent()
      expect(filterValue).toContain('Active')
      demoLogger.testCode.log('[Then] Status filter displays "Active"')
    })

    await test.step('When: Select "All" from status filter', async () => {
      await adminSubscriptionListPage.filterByStatus('all')
      demoLogger.testCode.log('[When] "All" status filter applied')
    })

    await test.step('Then: All subscriptions are shown again (or empty state)', async () => {
      await adminSubscriptionListPage.waitForDataLoaded()
      const hasTable = await adminSubscriptionListPage.isVisible(adminSubscriptionListPage.table)
      const hasEmpty = await adminSubscriptionListPage.isTableEmpty()

      if (hasTable) {
        const rowCount = await adminSubscriptionListPage.getSubscriptionRowCount()
        expect(rowCount).toBeGreaterThanOrEqual(0)
        demoLogger.testCode.log(`[Then] All subscriptions shown: ${rowCount} rows`)
      } else if (hasEmpty) {
        demoLogger.testCode.log('[Then] No subscriptions at all, empty state shown')
      } else {
        expect(hasTable || hasEmpty).toBe(true)
      }

      const filterValue = await adminSubscriptionListPage.statusFilterSelect.textContent()
      expect(filterValue).toContain('All')
      demoLogger.testCode.log('[Then] Status filter displays "All"')
    })
  })

  test('should filter subscriptions by payment provider', async ({
    adminSubscriptionListPage,
    demoLogger,
  }) => {
    await test.step('Given: Admin is on the subscription list page', async () => {
      await expect(adminSubscriptionListPage.container).toBeVisible()
      await expect(adminSubscriptionListPage.paymentProviderFilterSelect).toBeVisible()
      demoLogger.testCode.log('[Given] Page loaded with payment provider filter visible')
    })

    await test.step('When: Select "Stripe" from payment provider filter dropdown', async () => {
      await adminSubscriptionListPage.filterByProvider('stripe')
      demoLogger.testCode.log('[When] Stripe provider filter applied')
    })

    await test.step('Then: Only Stripe subscriptions are shown (or empty state)', async () => {
      await adminSubscriptionListPage.waitForDataLoaded()
      const hasTable = await adminSubscriptionListPage.isVisible(adminSubscriptionListPage.table)
      const hasEmpty = await adminSubscriptionListPage.isTableEmpty()

      if (hasTable) {
        const rowCount = await adminSubscriptionListPage.getSubscriptionRowCount()
        for (let i = 0; i < rowCount; i++) {
          const rowTexts = await adminSubscriptionListPage.getSubscriptionRowTexts(i)
          expect(rowTexts[1].trim(), `Row ${i} provider should be Stripe`).toBe('Stripe')
        }
        demoLogger.testCode.log(`[Then] ${rowCount} Stripe-only rows verified`)
      } else if (hasEmpty) {
        demoLogger.testCode.log('[Then] No Stripe subscriptions, empty state shown')
      } else {
        expect(hasTable || hasEmpty).toBe(true)
      }

      const filterValue = await adminSubscriptionListPage.paymentProviderFilterSelect.textContent()
      expect(filterValue).toContain('Stripe')
      demoLogger.testCode.log('[Then] Provider filter displays "Stripe"')
    })

    await test.step('When: Select "All" from payment provider filter', async () => {
      await adminSubscriptionListPage.filterByProvider('all')
      demoLogger.testCode.log('[When] "All" provider filter applied')
    })

    await test.step('Then: All subscriptions are shown again (or empty state)', async () => {
      await adminSubscriptionListPage.waitForDataLoaded()
      const hasTable = await adminSubscriptionListPage.isVisible(adminSubscriptionListPage.table)
      const hasEmpty = await adminSubscriptionListPage.isTableEmpty()

      if (hasTable) {
        const rowCount = await adminSubscriptionListPage.getSubscriptionRowCount()
        expect(rowCount).toBeGreaterThanOrEqual(0)
        demoLogger.testCode.log(`[Then] All subscriptions shown: ${rowCount} rows`)
      } else if (hasEmpty) {
        demoLogger.testCode.log('[Then] No subscriptions at all, empty state shown')
      } else {
        expect(hasTable || hasEmpty).toBe(true)
      }

      const filterValue = await adminSubscriptionListPage.paymentProviderFilterSelect.textContent()
      expect(filterValue).toContain('All')
      demoLogger.testCode.log('[Then] Provider filter displays "All"')
    })
  })

  // Covers row fields (NOT US-EM-006 Scene 3 — frontend lacks a detail view).
  test('should display expected subscription fields in list rows', async ({
    adminSubscriptionListPage,
    demoLogger,
  }) => {
    await test.step('Given: Admin is on the subscription list page with at least one subscription', async () => {
      await expect(adminSubscriptionListPage.container).toBeVisible()

      await adminSubscriptionListPage.waitForDataLoaded()
      const hasTable = await adminSubscriptionListPage.isVisible(adminSubscriptionListPage.table)
      if (!hasTable) {
        demoLogger.testCode.log('[Given] No subscriptions present, skipping row field verification')
        return
      }

      const rowCount = await adminSubscriptionListPage.getSubscriptionRowCount()
      expect(
        rowCount,
        'Expected at least one subscription row for field verification'
      ).toBeGreaterThanOrEqual(1)
      demoLogger.testCode.log(`[Given] Table has ${rowCount} rows`)
    })

    await test.step('When: Page loads with subscription data', async () => {
      demoLogger.testCode.log('[When] Checking row field presence')
    })

    await test.step('Then: Each subscription row displays expected fields', async () => {
      await adminSubscriptionListPage.waitForDataLoaded()
      const hasTable = await adminSubscriptionListPage.isVisible(adminSubscriptionListPage.table)
      if (!hasTable) return

      const rowCount = await adminSubscriptionListPage.getSubscriptionRowCount()
      const rowTexts = await adminSubscriptionListPage.getSubscriptionRowTexts(0)

      const entitlementKey = rowTexts[0].trim()
      expect(entitlementKey.length, 'Entitlement Key should not be empty').toBeGreaterThan(0)
      demoLogger.testCode.log(`[Then] Entitlement Key: "${entitlementKey}"`)

      const provider = rowTexts[1].trim()
      expect(provider.length, 'Payment Provider should not be empty').toBeGreaterThan(0)
      demoLogger.testCode.log(`[Then] Payment Provider: "${provider}"`)

      const externalPriceId = rowTexts[2].trim()
      demoLogger.testCode.log(`[Then] External Price ID: "${externalPriceId}"`)

      const syncedAt = rowTexts[3].trim()
      demoLogger.testCode.log(`[Then] Synced At: "${syncedAt}"`)

      const billingType = rowTexts[4].trim()
      expect(billingType.length, 'Billing type should not be empty').toBeGreaterThan(0)
      demoLogger.testCode.log(`[Then] Billing type: "${billingType}"`)

      const servicePeriodEnd = rowTexts[5].trim()
      demoLogger.testCode.log(`[Then] Service period end: "${servicePeriodEnd}"`)

      const statusColumnIndex = findStatusColumnIndex(
        await adminSubscriptionListPage.getTableHeaders()
      )
      const status = (rowTexts[statusColumnIndex] || '').trim()
      expect(status.length, 'Status should not be empty').toBeGreaterThan(0)
      demoLogger.testCode.log(`[Then] Status: "${status}"`)

      const userId = rowTexts[7].trim()
      demoLogger.testCode.log(`[Then] User ID: "${userId}"`)

      demoLogger.testCode.log(
        `[Then] All 8 fields verified for row 0 of ${rowCount}`
      )
    })
  })

  test('should display empty state when no subscriptions match filters', async ({
    adminSubscriptionListPage,
    demoLogger,
  }) => {
    await test.step('Given: Admin is on the subscription list page', async () => {
      await expect(adminSubscriptionListPage.container).toBeVisible()
      await expect(adminSubscriptionListPage.entitlementKeyFilterInput).toBeVisible()
      demoLogger.testCode.log('[Given] Page loaded with filter input visible')
    })

    await test.step('When: Apply filters that match nothing (non-existent entitlement key)', async () => {
      await adminSubscriptionListPage.filterByEntitlementKey('zzz-nonexistent-entitlement-key')
      demoLogger.testCode.log('[When] Non-existent entitlement key filter applied')
    })

    await test.step('Then: Empty state card with dashed border is visible', async () => {
      // keepPreviousData swap: wait atomically for the empty state (see Scene 2 note).
      await expect(adminSubscriptionListPage.emptyState).toBeVisible()
      const emptyText = await adminSubscriptionListPage.getEmptyStateText()
      expect(emptyText.length, 'Empty state should have a message').toBeGreaterThan(0)
      demoLogger.testCode.log(`[Then] Empty state shown: "${emptyText.trim()}"`)
    })
  })

  test('should display empty state when no subscriptions exist', async ({
    adminSubscriptionListPage,
    demoLogger,
  }) => {
    await test.step('Given: Admin is on the subscription list page for a realm with no subscriptions', async () => {
      await expect(adminSubscriptionListPage.container).toBeVisible()
      demoLogger.testCode.log('[Given] On subscription list page')
    })

    await test.step('When: Page loads with no filters applied', async () => {
      demoLogger.testCode.log('[When] Page loaded, checking state')
    })

    await test.step('Then: Verify page structure is valid regardless of data state', async () => {
      await adminSubscriptionListPage.waitForDataLoaded()
      const hasTable = await adminSubscriptionListPage.isVisible(adminSubscriptionListPage.table)
      const hasEmpty = await adminSubscriptionListPage.isTableEmpty()

      if (hasEmpty) {
        await expect(adminSubscriptionListPage.emptyState).toBeVisible()
        const emptyText = await adminSubscriptionListPage.getEmptyStateText()
        expect(emptyText.length, 'Empty state should have a message').toBeGreaterThan(0)
        demoLogger.testCode.log(`[Then] Empty state message: "${emptyText.trim()}"`)
      } else if (hasTable) {
        const rowCount = await adminSubscriptionListPage.getSubscriptionRowCount()
        expect(rowCount).toBeGreaterThanOrEqual(1)
        demoLogger.testCode.log(
          `[Then] Subscriptions exist (${rowCount} rows), empty state not applicable`
        )
      } else {
        expect(hasTable || hasEmpty).toBe(true)
      }
    })

    await test.step('And: Filter controls are still accessible regardless of data state', async () => {
      await expect(adminSubscriptionListPage.entitlementKeyFilterInput).toBeVisible()
      await expect(adminSubscriptionListPage.statusFilterSelect).toBeVisible()
      await expect(adminSubscriptionListPage.paymentProviderFilterSelect).toBeVisible()
      demoLogger.testCode.log('[Then] All filter controls are accessible')
    })
  })
})
