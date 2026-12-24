// US-UA-005: self-service attributes on /{realmId}/user/profile; nickname/email
// flows have their own components and demos
import { expect, type Page, type Response } from '@playwright/test'
import { BasePage } from './base-page'
import { SELECTORS } from '../selectors'

const isProfileAttributesPut = (response: Response) =>
  new URL(response.url()).pathname === '/api/user/profile/attributes' &&
  response.request().method() === 'PUT'

export class ProfilePage extends BasePage {
  private static readonly ATTRIBUTE_PREFIX = 'my-attribute-'

  readonly selfServiceSection = this.page.locator(SELECTORS.userAttributes.selfServiceSection)
  readonly saveButton = this.page.locator(SELECTORS.userAttributes.selfServiceSaveButton)
  // Readiness anchor: the email row always renders
  readonly emailDisplay = this.page.locator(SELECTORS.changeEmail.emailDisplay)

  constructor(page: Page) {
    super(page)
  }

  private attributeField(kind: 'input' | 'select' | 'error', name: string) {
    return this.page.locator(
      SELECTORS.userAttributes.attributeField(ProfilePage.ATTRIBUTE_PREFIX, name, kind)
    )
  }

  // selfServiceSection renders only when the realm declares >=1 self-editable
  // attribute, so it is NOT a readiness anchor
  async open(realmId: string): Promise<void> {
    await this.goto(`/${realmId}/user/profile`)
    await expect(this.emailDisplay).toBeVisible({ timeout: 10000 })
  }

  attributeInput(name: string) {
    return this.attributeField('input', name)
  }

  attributeError(name: string) {
    return this.attributeField('error', name)
  }

  // The form re-renders persisted values from the PUT response, so a settled
  // request is the persistence signal (no toast assertions)
  async saveAttributes(): Promise<void> {
    const saved = this.page.waitForResponse(isProfileAttributesPut, { timeout: 10000 })
    await this.smartClick(this.saveButton)
    expect((await saved).ok(), 'Self-service attribute save must persist').toBe(true)
  }

  // Kind-agnostic union; absent attributes assert toHaveCount(0) on it
  attributeFieldAny(name: string) {
    return this.page.locator(
      SELECTORS.userAttributes.attributeField(ProfilePage.ATTRIBUTE_PREFIX, name, 'input')
    ).or(this.page.locator(
      SELECTORS.userAttributes.attributeField(ProfilePage.ATTRIBUTE_PREFIX, name, 'select')
    ))
  }

  // Client mirrors the unambiguous validation rules, so a mirrored violation is rejected
  // locally with no network traffic; a short response window fails the step if a PUT does
  // go out (which would mean the mirroring contract is broken)
  async expectClientRejectedSave(name: string): Promise<void> {
    const sent = this.page
      .waitForResponse(isProfileAttributesPut, { timeout: 4000 })
      .then(
        () => 'sent' as const,
        () => 'not-sent' as const
      )
    await this.smartClick(this.saveButton)
    const outcome = await sent
    if (outcome === 'sent') {
      throw new Error(
        `Expected a client-side rejection for "${name}", but a PUT /api/user/profile/attributes went out`
      )
    }
    await expect(this.attributeError(name)).toBeVisible({ timeout: 5000 })
  }
}
