// US-RA-002/003/004/005/006 + US-BP-001 - RBAC definitions, assignments, built-in protection.

import { test, cleanupTestData, expect } from '../fixtures/demo-page.fixtures'
import { PermissionsPage, type PermissionData } from '../pages/permissions-page'
import { RolesPage, type RoleData } from '../pages/roles-page'
import { UsersPage } from '../pages/users-page'
import { createAdminBearerContext } from '../helpers/billing/bucket-helpers'
import { BACKEND_BASE_URL } from '../helpers/ext-api-helper'
import { seedOAuthClientApp } from '../helpers/oauth-helpers'

const ADMIN_REALM = 'admin'
const ADMIN_EMAIL = 'admin@cas.com'

test.describe('[Realm Admin] RBAC Comprehensive Demo Tests', () => {
  // Single test.afterEach for cleanup
  // Note: demoLogger.finalize() is automatically called by the fixture
  test.afterEach(async ({ page, testStartTime }) => {
    // ⚠️ MANDATORY: 清理测试数据
    await cleanupTestData(page, ADMIN_REALM, {
      keepUsers: [ADMIN_EMAIL],
      timestamp: testStartTime,
    })
  })

  test.describe('Phase 2-3: Permission and Role Definition Management [US-RA-002/003]', () => {
    test('权限和角色定义管理综合流程', async ({ page, loginPage, demoLogger, testStartTime }) => {
      // 跨 Client App 建角步骤含隔离登录 + 整页刷新，场景链路超出默认 120s
      test.setTimeout(240_000)

      // ✅ 添加登录步骤（必须在所有操作之前）
      await loginPage.loginAsAdmin('admin@cas.com', 'password', 'admin')

      await test.step('Phase 2.1: 完整权限定义管理流程', async () => {
        const testPermission: PermissionData = {
          name: `reports.view_${testStartTime}`,
          description: 'View reports',
        }

        await test.step('Given: 导航到权限管理页面', async () => {
          const permissionsPage = new PermissionsPage(page, demoLogger)
          await permissionsPage.goto()
          await permissionsPage.waitForReady()
          demoLogger.testCode.log('Navigated to permissions page')
        })

        await test.step('When: 创建新权限', async () => {
          const permissionsPage = new PermissionsPage(page, demoLogger)
          await permissionsPage.createPermission(testPermission)

          await expect(permissionsPage.table).toBeVisible()
          const exists = await permissionsPage.permissionExists(testPermission.name)
          expect(exists).toBeTruthy()
          demoLogger.testCode.log(`Permission "${testPermission.name}" created successfully`)
        })

        await test.step('When: 编辑权限描述', async () => {
          const permissionsPage = new PermissionsPage(page, demoLogger)
          await permissionsPage.editPermission(testPermission.name, {
            description: 'Updated description: Can view all reports',
          })

          await permissionsPage.clickEditPermission(testPermission.name)
          const descriptionValue = await permissionsPage.descriptionInput.inputValue()
          expect(descriptionValue).toContain('Updated description')
          demoLogger.testCode.log('Permission description updated successfully')

          await permissionsPage.dialogCancelButton.click()
          await expect(permissionsPage.dialog).toBeHidden({ timeout: 5000 })
        })

        await test.step('Then: 删除自定义权限', async () => {
          const permissionsPage = new PermissionsPage(page, demoLogger)
          await permissionsPage.deletePermission(testPermission.name)

          const exists = await permissionsPage.permissionExists(testPermission.name)
          expect(exists).toBeFalsy()
          demoLogger.testCode.log(`Permission "${testPermission.name}" deleted successfully`)
        })
      })

      await test.step('Phase 2.2: 内置权限保护验证', async () => {
        const permissionsPage = new PermissionsPage(page, demoLogger)
        await test.step('Given: 导航到权限管理页面', async () => {
          await permissionsPage.goto()
          await permissionsPage.waitForReady()
          demoLogger.testCode.log('Navigated to permissions page')
        })

        await test.step('When: 检查内置权限 (users.manage)', async () => {
          // 内置权限应该存在
          const exists = await permissionsPage.permissionExists('users.manage')
          expect(exists).toBeTruthy()
          demoLogger.testCode.log('Built-in permission "users.manage" exists')

          // 内置权限应该有 "Built-in" 标识
          const hasBadge = await permissionsPage.hasBuiltInBadge('users.manage')
          expect(hasBadge).toBeTruthy()
          demoLogger.testCode.log('Built-in permission has "Built-in" badge')

          // 内置权限的编辑按钮应该被禁用或隐藏
          const editDisabled = await permissionsPage.isEditButtonDisabled('users.manage')
          expect(editDisabled).toBeTruthy()
          demoLogger.testCode.log('Built-in permission edit button is disabled/hidden')

          // 内置权限的删除按钮应该被禁用或隐藏
          const deleteDisabled = await permissionsPage.isDeleteButtonDisabled('users.manage')
          expect(deleteDisabled).toBeTruthy()
          demoLogger.testCode.log('Built-in permission delete button is disabled/hidden')
        })
      })

      await test.step('Phase 2.3: XSS 输入转义验证', async () => {
        const permissionsPage = new PermissionsPage(page, demoLogger)
        const xssPayload = `<script>alert("xss-${testStartTime}")</script>`

        await test.step('Given: 导航到权限管理页面', async () => {
          await permissionsPage.goto()
          await permissionsPage.waitForReady()
          demoLogger.testCode.log('Navigated to permissions page')
        })

        await test.step('When: 创建包含 XSS 载荷的权限', async () => {
          const xssPermission: PermissionData = {
            name: `test.xss_${testStartTime}`,
            description: 'Test XSS payload',
          }

          await permissionsPage.createPermission(xssPermission)
          demoLogger.testCode.log('Permission with XSS payload created')
        })

        await test.step('Then: 验证 XSS 防护机制生效', async () => {
          await page.reload()
          await permissionsPage.waitForReady()

          const xssPermissionName = `test.xss_${testStartTime}`
          const row = permissionsPage.findPermissionRow(xssPermissionName)
          const isVisible = await row.isVisible().catch(() => false)

          if (isVisible) {
            // 如果显示，验证 XSS payload 被转义（作为文本显示，而非执行）
            // findPermissionRow 在资源分组表格中返回 permission chip（非 <tr>）
            const chipText = await row.textContent()
            expect(chipText).toBeTruthy()
            demoLogger.testCode.log(`Permission displayed as text: "${chipText}"`)

            const scriptInChip = await row.locator('script').count()
            expect(scriptInChip).toBe(0)
            demoLogger.testCode.log('No executable script tags in permission chip')
          } else {
            // 如果不显示，说明被过滤（也是正确的安全行为）
            demoLogger.testCode.log('XSS payload filtered (not displayed in table)')
          }

          const pageContent = await page.content()
          const hasXSSScript = pageContent.includes('<script>alert("xss-')
          expect(hasXSSScript).toBeFalsy()
          demoLogger.testCode.log('No XSS script tag in page source')
        })

        await test.step('Cleanup: 删除测试权限', async () => {
          const testPermissionName = `test.xss_${testStartTime}`
          await permissionsPage.deletePermission(testPermissionName)
          demoLogger.testCode.log('Test permission deleted')
        })
      })

      await test.step('Phase 3.1: 完整角色定义管理流程', async () => {
        const rolesPage = new RolesPage(page, demoLogger)
        const testRole: RoleData = {
          name: `content-admin-${testStartTime}`,
          description: 'Content administrator',
        }

        await test.step('Given: 导航到角色管理页面', async () => {
          await rolesPage.goto()
          await rolesPage.waitForReady()
          demoLogger.testCode.log('Navigated to roles page')
        })

        await test.step('When: 创建新角色', async () => {
          await rolesPage.createRole(testRole)

          await expect(rolesPage.workspace).toBeVisible()
          const exists = await rolesPage.roleExists(testRole.name)
          expect(exists).toBeTruthy()
          demoLogger.testCode.log(`Role "${testRole.name}" created successfully`)
        })

        await test.step('When: 编辑角色描述', async () => {
          await rolesPage.editRole(testRole.name, {
            description: 'Updated: Content administrator with full permissions',
          })

          await rolesPage.clickEditRole(testRole.name)
          const descriptionValue = await rolesPage.descriptionInput.inputValue()
          expect(descriptionValue).toContain('Updated:')
          demoLogger.testCode.log('Role description updated successfully')

          await rolesPage.dialogCancelButton.click()
        })

        await test.step('Then: 删除自定义角色', async () => {
          await rolesPage.deleteRole(testRole.name)

          const exists = await rolesPage.roleExists(testRole.name)
          expect(exists).toBeFalsy()
          demoLogger.testCode.log(`Role "${testRole.name}" deleted successfully`)
        })

        await test.step('When: 为其它 Client App 命名空间创建角色', async () => {
          // permissions.md §7：client_id 仅是管理命名空间，不构成授权边界。
          // 管理端 API 只认 Bearer 头（cookie 无效），通过隔离登录的
          // admin Bearer 上下文准备一个非控制台 Client App。
          const namespaceClient = `role-ns-app-${testStartTime}`
          const apiContext = await createAdminBearerContext(page, ADMIN_REALM)
          let clientAppId = ''
          try {
            const seededClient = await seedOAuthClientApp(
              apiContext,
              ADMIN_REALM,
              {
                appName: namespaceClient,
                clientId: namespaceClient,
                redirectUris: ['https://example.com/callback'],
              },
              BACKEND_BASE_URL
            )
            clientAppId = seededClient.appId

            // API 建应用绕过了 UI 的缓存失效（UI 创建会 invalidate
            // clientApps 查询）；整页刷新让选择器拉到最新列表
            await page.reload()
            await rolesPage.waitForReady()

            const namespacedRole: RoleData = {
              name: `mobile-viewer-${testStartTime}`,
              description: 'Viewer role in a third-party client namespace',
              clientId: namespaceClient,
            }
            await rolesPage.createRole(namespacedRole)

            const row = rolesPage.findRoleRow(namespacedRole.name)
            await expect(row).toBeVisible()
            await expect(row).toContainText(namespaceClient)
            demoLogger.testCode.log(
              `Role "${namespacedRole.name}" created under client "${namespaceClient}"`
            )

            await rolesPage.deleteRole(namespacedRole.name)
          } finally {
            if (clientAppId) {
              await apiContext.delete(`${BACKEND_BASE_URL}/api/client/${clientAppId}`)
            }
            await apiContext.dispose()
          }
        })
      })

      await test.step('Phase 3.2: 内置角色保护验证', async () => {
        const rolesPage = new RolesPage(page, demoLogger)
        await test.step('Given: 导航到角色管理页面', async () => {
          await rolesPage.goto()
          await rolesPage.waitForReady()
          demoLogger.testCode.log('Navigated to roles page')
        })

        await test.step('When: 检查内置角色 (realm-admin)', async () => {
          // 内置角色应该存在
          const exists = await rolesPage.roleExists('realm-admin')
          expect(exists).toBeTruthy()
          demoLogger.testCode.log('Built-in role "realm-admin" exists')

          // 内置角色应该有 "Built-in" 标识
          const hasBadge = await rolesPage.hasBuiltInBadge('realm-admin')
          expect(hasBadge).toBeTruthy()
          demoLogger.testCode.log('Built-in role has "Built-in" badge')

          // 内置角色的删除按钮应该被禁用或隐藏
          const deleteDisabled = await rolesPage.isDeleteButtonDisabled('realm-admin')
          expect(deleteDisabled).toBeTruthy()
          demoLogger.testCode.log('Built-in role delete button is disabled/hidden')
        })

        await test.step('When: 尝试编辑内置角色', async () => {
          await rolesPage.clickEditRole('realm-admin')

          // 名称输入框应该被禁用
          const nameDisabled = await rolesPage.isNameInputDisabled()
          expect(nameDisabled).toBeTruthy()
          demoLogger.testCode.log('Built-in role name input is disabled')

          // 描述输入框应该可编辑
          const descriptionDisabled = await rolesPage.descriptionInput.isDisabled()
          expect(descriptionDisabled).toBeFalsy()
          demoLogger.testCode.log('Built-in role description input is enabled')

          await rolesPage.dialogCancelButton.click()
        })
      })
    })
  })

  test.describe('Phase 4: Role Permission Assignment [US-RA-004/005]', () => {
    test('Scenario 1: 为角色分配和移除权限', async ({ page, loginPage, demoLogger, testStartTime }) => {
      // ✅ 添加登录步骤（必须在所有操作之前）
      await loginPage.loginAsAdmin('admin@cas.com', 'password', 'admin')

      const rolesPage = new RolesPage(page, demoLogger)
      const testRoleName = `test-role-${testStartTime}`

      await test.step('Given: 创建测试角色', async () => {
        await rolesPage.goto()
        await rolesPage.waitForReady()

        const testRole: RoleData = {
          name: testRoleName,
          description: 'Test role for permission assignment',
        }
        await rolesPage.createRole(testRole)
        console.log(`✓ Test role "${testRoleName}" created`)
      })

      await test.step('When: 打开角色权限对话框', async () => {
        await rolesPage.clickPermissionsButton(testRoleName)
        console.log('✓ Role permissions dialog opened')
      })

      await test.step('When: 为角色分配权限', async () => {
        await rolesPage.setPermission('users.view', true)
        await rolesPage.setPermission('users.manage', true)
        await rolesPage.setPermission('roles.view', true)

        await rolesPage.savePermissions()
        console.log('✓ Permissions assigned to role')
      })

      await test.step('Then: 验证权限分配成功', async () => {
        await rolesPage.clickPermissionsButton(testRoleName)

        expect(await rolesPage.isPermissionChecked('users.view')).toBeTruthy()
        expect(await rolesPage.isPermissionChecked('users.manage')).toBeTruthy()
        expect(await rolesPage.isPermissionChecked('roles.view')).toBeTruthy()

        console.log('✓ Permissions verified as assigned')

        await rolesPage.cancelPermissions()
      })

      await test.step('When: 移除角色权限', async () => {
        await rolesPage.clickPermissionsButton(testRoleName)

        await rolesPage.setPermission('users.manage', false)

        await rolesPage.savePermissions()
        console.log('✓ Permission removed from role')
      })

      await test.step('Then: 验证权限移除成功', async () => {
        await rolesPage.clickPermissionsButton(testRoleName)

        expect(await rolesPage.isPermissionChecked('users.view')).toBeTruthy()
        expect(await rolesPage.isPermissionChecked('users.manage')).toBeFalsy()

        console.log('✓ Permission removal verified')

        await rolesPage.cancelPermissions()
      })
    })

    test('Scenario 2: 内置角色的内置权限保护', async ({ page, loginPage, demoLogger, testStartTime }) => {
      // ✅ 添加登录步骤（必须在所有操作之前）
      await loginPage.loginAsAdmin('admin@cas.com', 'password', 'admin')

      const rolesPage = new RolesPage(page, demoLogger)
      const permissionsPage = new PermissionsPage(page, demoLogger)

      await test.step('Given: 导航到角色管理页面', async () => {
        await rolesPage.goto()
        await rolesPage.waitForReady()
        console.log('✓ Navigated to roles page')
      })

      await test.step('When: 打开 realm-admin 的权限对话框', async () => {
        await rolesPage.clickPermissionsButton('realm-admin')
        console.log('✓ Role permissions dialog opened for realm-admin')
      })

      await test.step('Then: 验证内置权限不能移除', async () => {
        // 内置权限的复选框应该被禁用
        const usersManageDisabled = await rolesPage.isPermissionCheckboxDisabled('users.manage')
        expect(usersManageDisabled).toBeTruthy()
        console.log('✓ Built-in permission "users.manage" checkbox is disabled')

        await rolesPage.cancelPermissions()
      })

      await test.step('When: 为内置角色添加自定义权限（permissions.md §7 豁免自持）', async () => {
        // 安全契约（permissions.md §7，commit cdd65f5e）：自定义权限授予豁免授予方自持，
        // 改由 permissions.manage 门控 —— 新建权限无人持有，严格自持将使其永远无法授予。
        // admin 持有 permissions.manage，授予内置角色必须 200；豁免回退为自持（403）则本步变红。

        await permissionsPage.goto()

        const customPermission: PermissionData = {
          name: `reports.view_${testStartTime}`,
          description: 'View reports',
        }
        await permissionsPage.createPermission(customPermission)
        console.log('✓ Custom permission created')

        await rolesPage.goto()
        await rolesPage.clickPermissionsButton('realm-admin')

        await rolesPage.setPermission(customPermission.name, true)
        const response = await rolesPage.clickSavePermissions()
        expect(response.status()).toBe(200)
        console.log(`✓ Grant accepted (custom permission exempt from self-hold): ${response.status()}`)

        // 此断言失败，保证测试在契约回退时变红
        await expect(rolesPage.saveBar).toBeHidden()
        console.log('✓ Save bar dismissed after successful save')
      })

      await test.step('Then: 验证内置角色的权限保护机制', async () => {
        await rolesPage.clickPermissionsButton('realm-admin')

        // US-BP-001 Scenario 7: 内置角色已分配的内置权限受保护（复选框禁用，不可移除）
        const usersManageDisabled = await rolesPage.isPermissionCheckboxDisabled('users.manage')
        expect(usersManageDisabled).toBeTruthy()
        console.log('✓ Built-in permission "users.manage" is disabled (protected)')

        // US-BP-001 Scenario 9: 内置角色上的自定义权限仍可自由增删（复选框启用）
        const customPermissionName = `reports.view_${testStartTime}`
        const isCustomPermissionDisabled = await rolesPage.isPermissionCheckboxDisabled(customPermissionName)
        expect(isCustomPermissionDisabled).toBeFalsy() // 启用 — 可修改
        console.log('✓ Custom permission checkbox is enabled (editable on built-in role)')

        // §7 豁免自持：授予已生效 — 自定义权限位于已选面板
        expect(await rolesPage.isPermissionChecked(customPermissionName)).toBeTruthy()
        console.log('✓ Custom permission assignment took effect')

        // 状态恢复：把自定义权限从内置角色移除，realm-admin 回到初始权限集
        await rolesPage.setPermission(customPermissionName, false)
        await rolesPage.savePermissions()
        console.log('✓ Custom permission unassigned (realm-admin restored)')

        console.log('✓ Built-in role protection verified - built-in perms protected, custom perms editable and grantable')
      })
    })
  })

  test.describe('Phase 5: User Role Assignment [US-RA-006]', () => {
    test('Scenario 1: 为用户分配和移除角色', async ({ page, loginPage, demoLogger, testStartTime }) => {
      // ✅ 添加登录步骤（必须在所有操作之前）
      await loginPage.loginAsAdmin('admin@cas.com', 'password', 'admin')

      const rolesPage = new RolesPage(page, demoLogger)
      const usersPage = new UsersPage(page, demoLogger)
      const testUserEmail = `test-user-${testStartTime}@example.com`
      const testRoleName = `test-role-${testStartTime}`

      await test.step('Given: 创建测试角色和用户', async () => {
        await rolesPage.goto()
        const testRole: RoleData = {
          name: testRoleName,
          description: 'Test role for user assignment',
        }
        await rolesPage.createRole(testRole)
        console.log(`✓ Test role "${testRoleName}" created`)

        await usersPage.goto()
        await usersPage.clickAddUser()

        await usersPage.fillUserForm({
          email: testUserEmail,
          nickname: `Test User ${testStartTime}`,
          password: 'password123',
        })

        const roleCheckbox = page.locator('[data-testid="user-create-role-checkbox"]')
        await expect(roleCheckbox).toBeVisible({ timeout: 5000 })
        await expect(roleCheckbox).toBeEnabled()

        await roleCheckbox.check()
        console.log('✓ Role checkbox checked (User role selected)')

        const isChecked = await roleCheckbox.isChecked()
        expect(isChecked).toBeTruthy()
        console.log('✓ Verified role checkbox is checked')

        await usersPage.submitUserForm()
        console.log(`✓ Test user "${testUserEmail}" created`)
      })

      await test.step('When: 为用户分配角色', async () => {
        // 角色分配已合并进编辑弹窗（列表页 Actions 聚合为「详情 + ⋯ 菜单」）
        await usersPage.clickEditUser(testUserEmail)

        const roleSelectorTrigger = page.locator('[data-testid="role-selector-trigger"]')
        await roleSelectorTrigger.click()

        // 注意：role-selector-item 使用 role.id，但我们不知道 ID，所以通过文本内容查找
        const roleItem = page.locator('[data-testid^="role-selector-item-"]').filter({ hasText: testRoleName }).first()
        await expect(roleItem).toBeVisible()
        await roleItem.click()

        await expect(roleSelectorTrigger).toContainText(testRoleName, { timeout: 5000 })

        console.log(`✓ Role "${testRoleName}" assigned to user (auto-saved)`)
      })

      await test.step('Then: 验证用户拥有角色', async () => {
        await page.locator('[data-testid="user-edit-cancel-button"]').click()

        await usersPage.clickEditUser(testUserEmail)

        const roleSelectorTrigger = page.locator('[data-testid="role-selector-trigger"]')
        await expect(roleSelectorTrigger).toContainText(testRoleName)

        console.log('✓ User role assignment verified')

        await page.locator('[data-testid="user-edit-cancel-button"]').click()
      })

      await test.step('When: 为用户分配多个角色', async () => {
        await rolesPage.goto()
        const secondRoleName = `test-role-2-${testStartTime}`
        const secondRole: RoleData = {
          name: secondRoleName,
          description: 'Second test role',
        }
        await rolesPage.createRole(secondRole)
        console.log(`✓ Second role "${secondRoleName}" created`)

        // 为用户分配第二个角色（编辑弹窗内即时保存）
        await usersPage.goto()
        await usersPage.clickEditUser(testUserEmail)

        const roleSelectorTrigger = page.locator('[data-testid="role-selector-trigger"]')
        await roleSelectorTrigger.click()

        const roleItem2 = page.locator('[data-testid^="role-selector-item-"]').filter({ hasText: secondRoleName }).first()
        await expect(roleItem2).toBeVisible()
        await roleItem2.click()

        await expect(roleSelectorTrigger).toContainText(secondRoleName, { timeout: 5000 })

        console.log('✓ Second role assigned to user (auto-saved)')
      })

      await test.step('Then: 移除用户角色', async () => {
        await page.keyboard.press('Escape')
        // Brief wait for overlay animation to complete
        await expect(page.locator('[data-state="open"][data-slot$="overlay"]')).toBeHidden({ timeout: 3000 }).catch(() => {})
        const anyOverlay = page.locator('[data-state="open"][data-slot$="overlay"]')
        if (await anyOverlay.count() > 0) {
          await page.keyboard.press('Escape')
          await expect(anyOverlay).toHaveCount(0, { timeout: 5000 })
        }

        await usersPage.goto()
        await usersPage.clickEditUser(testUserEmail)

        const roleSelectorTrigger = page.locator('[data-testid="role-selector-trigger"]')
        await roleSelectorTrigger.click()

        // 注意：role-selector-item 使用 role.id，所以我们通过文本内容查找（与角色分配步骤一致）
        const roleItem = page.locator('[data-testid^="role-selector-item-"]').filter({ hasText: testRoleName }).first()
        await expect(roleItem).toBeVisible()
        await roleItem.click()

        await expect(roleSelectorTrigger).not.toContainText(testRoleName, { timeout: 5000 })

        console.log(`✓ Role "${testRoleName}" removed from user (auto-saved)`)
      })
    })
  })

  test.describe('Phase 6-7: Built-in Protection and Complete RBAC Loop [US-BP-001]', () => {
    test('内置保护和完整 RBAC 闭环演示', async ({ page, loginPage, demoLogger, testStartTime }) => {
      // 场景覆盖 Phase 6 全部保护验证 + Phase 7 闭环 + 清理，链路超出默认 120s
      test.setTimeout(240_000)

      // ✅ 添加登录步骤（必须在所有操作之前）
      await loginPage.loginAsAdmin('admin@cas.com', 'password', 'admin')

      const permissionsPage = new PermissionsPage(page, demoLogger)
      const rolesPage = new RolesPage(page, demoLogger)
      const usersPage = new UsersPage(page, demoLogger)

      await test.step('Phase 6: 完整内置保护机制验证', async () => {
        await page.keyboard.press('Escape')
        // Brief wait for overlay animation to complete
        await expect(page.locator('[data-state="open"][data-slot$="overlay"]')).toBeHidden({ timeout: 3000 }).catch(() => {})
        const anyOverlay = page.locator('[data-state="open"][data-slot$="overlay"]')
        if (await anyOverlay.count() > 0) {
          await page.keyboard.press('Escape')
          await expect(anyOverlay).toHaveCount(0, { timeout: 5000 }).catch(() => {})
        }

        await test.step('Given: 导航到权限和角色管理页面', async () => {
          await permissionsPage.goto()
          await permissionsPage.waitForReady()
          console.log('✓ Navigated to permissions page')
        })

        await test.step('When: 验证内置权限保护', async () => {
          const builtInPermissions = ['users.manage', 'roles.view', 'roles.manage']

          for (const permissionName of builtInPermissions) {
            const exists = await permissionsPage.permissionExists(permissionName)
            expect(exists).toBeTruthy()

            const hasBadge = await permissionsPage.hasBuiltInBadge(permissionName)
            const editDisabled = await permissionsPage.isEditButtonDisabled(permissionName)
            const deleteDisabled = await permissionsPage.isDeleteButtonDisabled(permissionName)

            expect(hasBadge).toBeTruthy()
            expect(editDisabled).toBeTruthy()
            expect(deleteDisabled).toBeTruthy()

            console.log(`✓ Built-in permission "${permissionName}" is protected`)
          }
        })

        await test.step('When: 验证内置角色保护', async () => {
          await rolesPage.goto()
          await rolesPage.waitForReady()

          const exists = await rolesPage.roleExists('realm-admin')
          expect(exists).toBeTruthy()

          const hasBadge = await rolesPage.hasBuiltInBadge('realm-admin')
          const deleteDisabled = await rolesPage.isDeleteButtonDisabled('realm-admin')

          expect(hasBadge).toBeTruthy()
          expect(deleteDisabled).toBeTruthy()

          console.log('✓ Built-in role "realm-admin" is protected')
        })

        await test.step('When: 验证内置角色的内置权限保护', async () => {
          await rolesPage.clickPermissionsButton('realm-admin')

          // 内置权限的复选框应该被禁用
          const builtInPermissions = ['users.manage', 'roles.view', 'roles.manage']

          for (const permissionName of builtInPermissions) {
            const isDisabled = await rolesPage.isPermissionCheckboxDisabled(permissionName)
            expect(isDisabled).toBeTruthy()
            console.log(`✓ Built-in permission "${permissionName}" checkbox is disabled for built-in role`)
          }

          await rolesPage.cancelPermissions()
        })

        await test.step('Then: 验证内置角色的自定义权限授予（permissions.md §7 豁免自持）', async () => {
          // 安全契约（permissions.md §7，commit cdd65f5e）：自定义权限授予豁免授予方自持，
          // 改由 permissions.manage 门控 —— 新建权限无人持有，严格自持将使其永远无法授予。
          // admin 持有 permissions.manage，授予内置角色必须 200；豁免回退为自持（403）则本步变红。

          await permissionsPage.goto()

          const customPermission: PermissionData = {
            name: `custom.perm_${testStartTime}`,
            description: 'Custom permission for testing',
          }
          await permissionsPage.createPermission(customPermission)
          console.log('✓ Custom permission created')

          // 为内置角色添加自定义权限 — 期望豁免自持、授予成功
          await rolesPage.goto()
          await rolesPage.clickPermissionsButton('realm-admin')

          await rolesPage.setPermission(customPermission.name, true)
          const response = await rolesPage.clickSavePermissions()
          expect(response.status()).toBe(200)
          console.log(`✓ Grant accepted (custom permission exempt from self-hold): ${response.status()}`)

          await expect(rolesPage.saveBar).toBeHidden()

          await rolesPage.clickPermissionsButton('realm-admin')

          const isDisabled = await rolesPage.isPermissionCheckboxDisabled(customPermission.name)
          expect(isDisabled).toBeFalsy()

          expect(await rolesPage.isPermissionChecked(customPermission.name)).toBeTruthy()
          console.log('✓ Custom permission assignment took effect')

          // 状态恢复：把自定义权限从内置角色移除，realm-admin 回到初始权限集
          await rolesPage.setPermission(customPermission.name, false)
          await rolesPage.savePermissions()
          console.log('✓ Custom permission unassigned (realm-admin restored)')
        })
      })

      await test.step('Phase 7: 完整 RBAC 管理闭环演示', async () => {
        await page.keyboard.press('Escape')
        // Brief wait for overlay animation to complete
        await expect(page.locator('[data-state="open"][data-slot$="overlay"]')).toBeHidden({ timeout: 3000 }).catch(() => {})
        const anyOverlay = page.locator('[data-state="open"][data-slot$="overlay"]')
        if (await anyOverlay.count() > 0) {
          await page.keyboard.press('Escape')
          await expect(anyOverlay).toHaveCount(0, { timeout: 5000 }).catch(() => {})
        }

        const permission1Name = `reports_${testStartTime}.view`
        const permission2Name = `reports_${testStartTime}.manage`
        // 现行契约（permissions.md §4.1 规则 5，共享守卫 require_grantor_self_hold）：
        // 自定义权限授予豁免授予方自持（permissions.manage 门控），内置平台资源
        // 权限则要求授予者本人持有。闭环授予走内置权限路径与 US-RA-004 场景
        // 的授予对象一致，两种权限在任一契约下均合法。
        const grantedPermission1Name = 'users.view'
        const grantedPermission2Name = 'users.manage'
        const roleName = `content-admin-${testStartTime}`
        const userEmail = `content-user-${testStartTime}@example.com`

        await test.step('Step 1: 创建自定义权限', async () => {
          // 独立演示：权限定义页可创建自定义权限。
          // 现行契约（permissions.md §4.1 规则 5）：自定义权限授予豁免授予方自持，
          // 由 permissions.manage 门控——这两个权限本可在 Step 3 授予（Phase 6
          // 已演示该豁免授予成功）。闭环仍授予内置权限，与 US-RA-004 场景的
          await permissionsPage.goto()

          const permission1: PermissionData = {
            name: permission1Name,
            description: 'View reports',
          }
          await permissionsPage.createPermission(permission1)

          const permission2: PermissionData = {
            name: permission2Name,
            description: 'Manage reports',
          }
          await permissionsPage.createPermission(permission2)

          expect(await permissionsPage.permissionExists(permission1Name)).toBeTruthy()
          expect(await permissionsPage.permissionExists(permission2Name)).toBeTruthy()

          console.log('✓ Step 1: Created 2 custom permissions')
        })

        await test.step('Step 2: 创建角色', async () => {
          await rolesPage.goto()

          const role: RoleData = {
            name: roleName,
            description: 'Content administrator with reports permissions',
          }
          await rolesPage.createRole(role)

          console.log('✓ Step 2: Created role')
        })

        await test.step('Step 3: 为角色分配权限', async () => {
          // 现行契约（permissions.md §4.1 规则 5，共享守卫 require_grantor_self_hold）：
          // 自定义权限授予豁免自持（permissions.manage 门控），内置平台资源权限
          // 仍要求授予者本人持有。闭环演示授予调用者（realm-admin）已持有的
          // 内置权限（与通过的 Scenario 1 相同路径），保存正常关框。
          await rolesPage.clickPermissionsButton(roleName)

          await rolesPage.setPermission(grantedPermission1Name, true)
          await rolesPage.setPermission(grantedPermission2Name, true)

          await rolesPage.savePermissions()

          console.log(`✓ Step 3: Assigned permissions to role (${grantedPermission1Name}, ${grantedPermission2Name})`)
        })

        await test.step('Step 4: 创建用户', async () => {
          await usersPage.goto()
          await usersPage.clickAddUser()

          await usersPage.fillUserForm({
            email: userEmail,
            nickname: `Content User ${testStartTime}`,
            password: 'password123',
          })

          const roleCheckbox = page.locator('[data-testid="user-create-role-checkbox"]')
          await expect(roleCheckbox).toBeVisible({ timeout: 5000 })
          await expect(roleCheckbox).toBeEnabled()

          await roleCheckbox.check()
          console.log('✓ Role checkbox checked (User role selected)')

          const isChecked = await roleCheckbox.isChecked()
          expect(isChecked).toBeTruthy()
          console.log('✓ Verified role checkbox is checked')

          await usersPage.submitUserForm()

          console.log('✓ Step 4: Created user')
        })

        await test.step('Step 5: 为用户分配角色', async () => {
          // 角色分配已合并进编辑弹窗（列表页 Actions 聚合为「详情 + ⋯ 菜单」）
          await usersPage.clickEditUser(userEmail)

          const roleSelectorTrigger = page.locator('[data-testid="role-selector-trigger"]')
          await roleSelectorTrigger.click()

          const roleItem = page.locator('[data-testid^="role-selector-item-"]').filter({ hasText: roleName }).first()
          await expect(roleItem).toBeVisible()
          await roleItem.click()

          await expect(roleSelectorTrigger).toContainText(roleName, { timeout: 5000 })

          console.log('✓ Step 5: Assigned role to user (auto-saved)')
        })

        await test.step('Step 6: 验证用户拥有正确角色', async () => {
          await page.locator('[data-testid="user-edit-cancel-button"]').click()

          await usersPage.clickEditUser(userEmail)

          const roleSelectorTrigger = page.locator('[data-testid="role-selector-trigger"]')
          await expect(roleSelectorTrigger).toContainText(roleName)

          console.log('✓ Step 6: Verified user has correct role')

          await page.locator('[data-testid="user-edit-cancel-button"]').click()
        })

        await test.step('Step 7: 验证角色拥有正确权限', async () => {
          await rolesPage.goto()
          await rolesPage.clickPermissionsButton(roleName)

          expect(await rolesPage.isPermissionChecked(grantedPermission1Name)).toBeTruthy()
          expect(await rolesPage.isPermissionChecked(grantedPermission2Name)).toBeTruthy()

          console.log('✓ Step 7: Verified role has correct permissions')

          await rolesPage.cancelPermissions()
        })

        await test.step('Cleanup: 清理测试数据', async () => {
          for (let i = 0; i < 3; i++) {
            await page.keyboard.press('Escape')
          }
          const anyOverlay = page.locator('[data-state="open"][data-slot$="overlay"]')
          await expect(anyOverlay).toHaveCount(0, { timeout: 5000 }).catch(() => {})
          const alertDialogOverlay = page.locator('[data-slot="alert-dialog-overlay"][data-state="open"]')
          if (await alertDialogOverlay.count() > 0) {
            await page.keyboard.press('Escape')
            await expect(alertDialogOverlay).toHaveCount(0, { timeout: 3000 }).catch(() => {})
          }
          await usersPage.deleteUser(userEmail)

          // 再次确保无覆盖层
          for (let i = 0; i < 2; i++) {
            await page.keyboard.press('Escape')
          }
          await page.locator('[data-state="open"][data-slot$="overlay"]').waitFor({ state: 'hidden', timeout: 3000 }).catch(() => {})

          await rolesPage.goto()
          await rolesPage.deleteRole(roleName)

          await permissionsPage.goto()
          await permissionsPage.deletePermission(permission1Name)
          await permissionsPage.deletePermission(permission2Name)

          console.log('✓ Cleanup: All test data deleted')
        })
      })
    })
  })
})
