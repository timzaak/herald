import AxeBuilder from '@axe-core/playwright'
import { expect, test, type Page } from '@playwright/test'
import { SELECTORS } from '../selectors'

// Only the new identity panel belongs to this feature, not the surrounding console.
export async function checkEnterprisePanel(page: Page, area: keyof typeof SELECTORS.enterprise) {
  const selector = SELECTORS.enterprise[area]
  const panel = page.locator(selector)
  await expect(panel).toBeVisible()
  const bounds = await panel.evaluate((el) => el.getBoundingClientRect().toJSON())
  expect(bounds.x).toBeGreaterThanOrEqual(0)
  expect(bounds.x + bounds.width).toBeLessThanOrEqual(page.viewportSize()!.width)
  if (area === 'settings' || area === 'scim') {
    expect(await page.getByRole('main').evaluate((el) => el.scrollWidth - el.clientWidth)).toBe(0)
  }
  const report = await new AxeBuilder({ page })
    .include(selector)
    .withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa'])
    .analyze()
  expect(report.passes.length).toBeGreaterThan(0)
  expect(report.violations.map((v) => [v.id, v.nodes.map((n) => n.target)])).toEqual([])
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true)
  const controls = panel.getByRole('button').or(panel.getByRole('combobox')).or(panel.getByRole('textbox'))
  const undersized = await controls.evaluateAll((nodes) =>
    nodes
      .filter((node) => {
        const box = node.getBoundingClientRect()
        return box.width < 44 || box.height < 44
      })
      .map((node) => node.getAttribute('aria-label') || node.textContent),
  )
  expect(undersized).toEqual([])
  const width = page.viewportSize()!.width
  const name = test.info().title.split(' ')[0] + '-' + area + '-' + width
  const run = process.env.DEMO_RUN_ID
  const path = run ? 'test-results/runs/' + run + '/' + name + '.png' : test.info().outputPath(name + '.png')
  if (area === 'scim') {
    await panel.getByRole('heading', { name: /^SCIM 2.0/ }).evaluate((el) => el.scrollIntoView())
  }
  await page.screenshot({ path, fullPage: true, animations: 'disabled' })
  await test.info().attach(name, { path, contentType: 'image/png' })
}
