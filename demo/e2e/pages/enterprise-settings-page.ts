import { checkEnterprisePanel } from './enterprise-accessibility'
import { DEMO_LDAP } from '../helpers/login-methods/ldap-setup'
import { expect } from '@playwright/test'
import { BasePage } from './base-page'

export class EnterpriseSettingsPage extends BasePage {
  private button(name: string) {
    return this.page.getByRole('button', { name, exact: true })
  }

  async emptyOrganization() {
    await this.goto('/admin/manage/settings?tab=enterprise-identity')
    const apps = this.page.getByRole('combobox', { name: 'Application' })
    const consoleOption = apps.locator('option').filter({ hasText: / · admin-web-console$/ })
    await apps.selectOption({ label: await consoleOption.innerText() })
    await expect(
      this.page.getByText('Ask the application owner to register the application and organization first.'),
    ).toBeVisible()
    await expect(apps).toBeEnabled()
  }

  async open(org: { appId: string; id: string }) {
    if (this.page.viewportSize()!.width < 768) {
      await this.goto('/admin/manage')
      await this.button('Admin Console').click()
      const drawer = this.page.getByRole('dialog', { name: 'Admin Console' })
      await drawer.getByRole('link', { name: 'Settings', exact: true }).click()
      await expect(drawer).toBeHidden()
      await this.button('General').click()
      await this.page.getByRole('tab', { name: 'Organization identity connections' }).click()
    } else {
      await this.goto('/admin/manage/settings?tab=enterprise-identity')
    }
    await this.page.getByRole('combobox', { name: 'Application' }).selectOption(org.appId)
    await this.page.getByRole('combobox', { name: 'Organization' }).selectOption(org.id)
    await expect(this.page.getByRole('heading', { name: /SAML 2.0 · North/ })).toBeVisible()
    await checkEnterprisePanel(this.page, 'settings')
  }

  async change(label: string, impact: RegExp, cancel = false) {
    const selected = await this.page
      .getByRole('combobox', { name: 'Organization' })
      .locator('option:checked')
      .innerText()
    expect(selected).toMatch(/^(North · North|South · South)$/)
    await this.button(label).click()
    const dialog = this.page.getByRole('alertdialog')
    await expect(dialog).toContainText(selected)
    await expect(dialog).toContainText(impact)
    await dialog.getByRole('button', { name: cancel ? 'Cancel' : label, exact: true }).click()
    await expect(dialog).toBeHidden()
  }

  async enableSaml(metadata: string, id: string) {
    await this.page.getByLabel('Import IdP metadata').fill(metadata)
    await this.button('Save').click()
    await expect(this.page.getByRole('button', { name: /^SAML 2.0 Disabled/ })).toBeVisible()
    await expect(this.page.getByLabel('SP XML')).toHaveValue(
      new RegExp('/api/auth/saml/admin/' + id + '/acs'),
    )
    await expect(this.page.getByRole('link', { name: 'Download SP metadata' })).toBeVisible()
    await this.change('Enable', /available/)
    await expect(this.button('Disable')).toBeEnabled()
  }

  async switchToLdap() {
    const ldap = this.page.getByRole('button', { name: /^Organization LDAP/ })
    await ldap.click()
    await expect(this.button('Enable')).toBeDisabled()
    await expect(this.page.getByText(/Disable the active sign-in method/)).toBeVisible()
    await this.page.getByRole('button', { name: /^SAML 2.0/ }).click()
    await this.change('Disable', /stops sign-in/)
    await expect(this.button('Enable')).toBeEnabled()
    await ldap.click()
    await this.page.getByLabel('Service account DN').fill(DEMO_LDAP.bindDn)
    await this.page.getByLabel('Service account password').fill(DEMO_LDAP.bindPassword)
    await this.change('Save', /Replacing/)
    await expect(this.page.getByText('Saved. Enable the connection when ready.')).toBeVisible()
    await this.change('Enable', /available/)
    await expect(ldap).toContainText('Enabled')
  }

  async disconnectLdap() {
    await this.page.getByRole('button', { name: /^Organization LDAP/ }).click()
    await this.page.getByLabel('Directory server URL').fill('ldaps://127.0.0.1:6363')
    await this.change('Save', /Replacing/)
    await expect(this.page.getByRole('status').filter({ hasText: 'Changes applied' })).toBeVisible()
  }

  async directory(org = 'North') {
    await this.page.getByRole('button', { name: /^SCIM 2.0/ }).click()
    await expect(this.page.getByRole('heading', { name: 'SCIM 2.0 · ' + org })).toBeVisible()
  }

  async interruptSave() {
    await this.directory()
    const source = this.page.getByRole('combobox', { name: 'Stable identifier source' })
    await source.selectOption('userName')
    let release!: () => void
    const pending = new Promise<void>((resolve) => {
      release = resolve
    })
    await this.page.route(
      '**/connections/scim',
      async (route) => {
        await pending
        await route.abort('timedout')
      },
      { times: 1 },
    )
    const save = this.button('Save')
    await save.evaluate((button) => {
      button.addEventListener(
        'click',
        () => {
          performance.mark('save-start')
          const observer = new MutationObserver(() => {
            if (document.body.innerText.includes('Applying changes…')) {
              performance.measure('save-feedback', 'save-start')
              observer.disconnect()
            }
          })
          observer.observe(document.body, { childList: true, subtree: true })
        },
        { once: true },
      )
    })
    try {
      await save.click()
      await expect(this.page.getByText('Applying changes…')).toBeVisible()
      const delay = await this.page.evaluate(() => performance.getEntriesByName('save-feedback')[0].duration)
      expect(delay).toBeLessThanOrEqual(100)
      await expect(save).toBeDisabled()
    } finally {
      release()
    }
    await expect(this.page.getByRole('alert')).toContainText('Result unknown')
    await expect(this.button('Save')).toBeDisabled()
    await this.button('Check current state').click()
    await expect(this.button('Save')).toBeEnabled()
    await expect(source).toHaveValue('userName')
  }

  async enableDirectory(org = 'North') {
    await this.directory(org)
    await expect(this.page.getByText('SCIM Base URL')).toBeVisible()
    await checkEnterprisePanel(this.page, 'scim')
    await this.button('Save').click()
    await expect(this.page.getByRole('button', { name: /^SCIM 2.0 Disabled/ })).toBeVisible()
    await this.change('Enable', /available/)
    await expect(this.button('Pause sync')).toBeEnabled()
    return this.issue()
  }

  async issue(rotate = false) {
    if (rotate) await this.change('Rotate token', /old token stops working immediately/)
    else await this.change('Issue token', /Copy this token now/)
    const field = this.page.getByRole('dialog').getByLabel('SCIM Bearer', { exact: true })
    const token = await field.inputValue()
    expect(token.length).toBeGreaterThan(20)
    await this.button('Close').click()
    await expect(field).toHaveCount(0)
    return token
  }
}
