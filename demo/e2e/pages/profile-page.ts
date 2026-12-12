/**
 * Profile Page Object (user-attributes, US-UA-005)
 *
 * Lightweight page object for the regular-user profile page at
 * /{realmId}/user/profile — structure mirrors pages/phone-security-page.ts.
 * Only the self-service attributes section is modeled here; the nickname /
 * email flows have their own components and demos.
 */
import { expect, type Page, type Response } from '@playwright/test'
import { BasePage } from './base-page'
import { SELECTORS } from '../selectors'

/** The self-service save request: PUT /api/user/profile/attributes. */
const isProfileAttributesPut = (response: Response) =>
  new URL(response.url()).pathname === '/api/user/profile/attributes' &&
  response.request().method() === 'PUT'

export class ProfilePage extends BasePage {
  /** Value-editor testid prefix inside the self-service form. */
  private static readonly ATTRIBUTE_PREFIX = 'my-attribute-'

  readonly selfServiceSection = this.page.locator(SELECTORS.userAttributes.selfServiceSection)
  readonly saveButton = this.page.locator(SELECTORS.userAttributes.selfServiceSaveButton)
  /** Profile-page readiness anchor (email row always renders). */
  readonly emailDisplay = this.page.locator(SELECTORS.changeEmail.emailDisplay)

  constructor(page: Page) {
    super(page)
  }

  private attributeField(kind: 'input' | 'select' | 'error', name: string) {
    return this.page.locator(
      SELECTORS.userAttributes.attributeField(ProfilePage.ATTRIBUTE_PREFIX, name, kind)
    )
  }

  /**
   * Open the profile page and wait for it to be ready. Callers that seed
   * self-editable attributes assert on selfServiceSection themselves — the
   * section renders only when the realm declares at least one self-editable
   * attribute, so it is NOT a general readiness anchor.
   */
  async open(realmId: string): Promise<void> {
    await this.goto(`/${realmId}/user/profile`)
    await expect(this.emailDisplay).toBeVisible({ timeout: 10000 })
  }

  /** Text input of a single-value, non-enum self-service attribute. */
  attributeInput(name: string) {
    return this.attributeField('input', name)
  }

  /** Field-level error region of a self-service attribute. */
  attributeError(name: string) {
    return this.attributeField('error', name)
  }

  /**
   * Save the self-service form and wait for the PUT to settle. The form
   * re-renders the persisted values from the PUT response, so a settled
   * request is the persistence signal (no toast assertions).
   */
  async saveAttributes(): Promise<void> {
    const saved = this.page.waitForResponse(isProfileAttributesPut, { timeout: 10000 })
    await this.smartClick(this.saveButton)
    expect((await saved).ok(), 'Self-service attribute save must persist').toBe(true)
  }

  /**
   * Whether an attribute is visible for editing (input or select trigger).
   * Kind-agnostic union — callers that know the kind can use the typed
   * accessor above; absent attributes assert `toHaveCount(0)` on this union.
   */
  attributeFieldAny(name: string) {
    return this.page.locator(
      SELECTORS.userAttributes.attributeField(ProfilePage.ATTRIBUTE_PREFIX, name, 'input')
    ).or(this.page.locator(
      SELECTORS.userAttributes.attributeField(ProfilePage.ATTRIBUTE_PREFIX, name, 'select')
    ))
  }

  /**
   * Submit expecting a CLIENT-side field rejection (no request goes out).
   *
   * The client mirrors the unambiguous rules (enum / explicit maxLength /
   * numeric shapes / required); a mirrored violation is rejected locally and
   * renders the field error without any network traffic. A short response
   * window proves the negative: if a PUT does go out, the mirroring contract
   * is broken and the step fails.
   */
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
