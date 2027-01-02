export const SELECTORS = {
  enterprise: {
    mfa: '[data-testid="totp-verification-form"]',
    settings: '[role="tabpanel"] section:has(select)',
    scim: '[role="tabpanel"] section:has(fieldset select)',
    login: '[data-testid="auth-page-root"] section:has(> h1)',
    challenge: '[data-testid="auth-page-root"] section:has(input[name="challenge"])',
  },
  login: {
    container: '[data-testid="login-card"], [data-testid="login-container"]',
    title: '[data-testid="login-title"]',
    usernameInput: '[data-testid="email-input"]',
    emailInput: '[data-testid="email-input"]',
    passwordInput: '[data-testid="password-input"]',
    submitButton: '[data-testid="login-submit-button"]',
    errorMessage: '[data-testid="login-error-message"]',
    registerLink: '[data-testid="register-link"]',
  },

  dashboard: {
    heading: 'h1:has-text("Dashboard")',
    statsRow: '[data-testid="dashboard-stats-row"]',
    totalUsersCard: '[data-testid="dashboard-total-users-card"]',
    newUsersCard: '[data-testid="dashboard-new-users-card"]',
    activeUsersCard: '[data-testid="dashboard-active-users-card"]',
    authTrendChart: '[data-testid="dashboard-auth-trend-chart"]',
    recentUsersCard: '[data-testid="dashboard-recent-users-card"]',
    recentAuditCard: '[data-testid="dashboard-recent-audit-card"]',
    recentPointsCard: '[data-testid="dashboard-recent-points-card"]',
    errorState: '[data-testid="dashboard-error"]',
    retryButton: '[data-testid="dashboard-retry-button"]',
    chartSkeleton: '[data-testid="dashboard-chart-skeleton"]',
  },

  sidebar: {
    container: '[data-testid="admin-sidebar"]',
    menuDashboard: '[data-testid="sidebar-menu-dashboard"]',
    menuUsers: '[data-testid="sidebar-menu-users"]',
    menuSettings: '[data-testid="sidebar-menu-settings"]',
    menuRealms: '[data-testid="sidebar-menu-realms"]',
    menuClientApps: '[data-testid="sidebar-menu-client-apps"]',
    menuAuthorization: '[data-testid="sidebar-menu-authorization"]',
    menuRolesPermissions: '[data-testid="sidebar-menu-roles-&-permissions"]',
    menuApiKeys: '[data-testid="sidebar-menu-api-keys"]',
    menuWebhooks: '[data-testid="sidebar-menu-webhooks"]',
    menuAuditLog: '[data-testid="sidebar-menu-audit-log"]',
    menuEntitlementMappings: '[data-testid="sidebar-menu-entitlement-mappings"]',
  },

  languageSwitcher: {
    trigger: '[data-testid="language-switcher"]',
    enItem: '[data-testid="language-switcher-item-en"]',
    zhItem: '[data-testid="language-switcher-item-zh-CN"]',
  },

  header: {
    container: '[data-testid="admin-header"]',
    userAvatar: '[data-testid="user-avatar"]',
    logoutButton: '[data-testid="logout-menu-item"]',
    userMenu: '[data-testid="user-menu"]',
    userDisplayName: '[data-testid="user-display-name"]',
  },

  audit: {
    container: '[data-testid="audit-page"]',
    heading: '[data-testid="audit-heading"]',
    table: '[data-testid="audit-table"]',
    filterBar: '[data-testid="audit-filter-bar"]',
    filterCategory: '[data-testid="audit-category-select"]',
    filterAction: '[data-testid="audit-action-select"]',
    filterActorId: '[data-testid="audit-actor-input"]',
    filterStartDate: '[data-testid="audit-start-date-input"]',
    filterEndDate: '[data-testid="audit-end-date-input"]',
    filterClear: '[data-testid="audit-clear-filters-button"]',
    tableLoading: '[data-testid="audit-table-loading"]',
    detailSheet: '[data-testid="audit-detail-sheet"]',
    detailError: '[data-testid="audit-detail-error"]',
    detailClose: '[data-testid="audit-detail-close-button"]',
    detailJson: '[data-testid="audit-detail-json"]',
    detailResult: '[data-testid="audit-detail-result"]',
    pagination: '[data-testid="audit-pagination"]',
    paginationPrevious: '[data-testid="audit-pagination-previous"]',
    paginationNext: '[data-testid="audit-pagination-next"]',
  },

  users: {
    container: '[data-testid="users-page"]',
    heading: '[data-testid="users-heading"]',
    table: '[data-testid="users-table"]',
    addButton:
      '[data-testid="add-user-button"], [data-testid="create-user-button"]',
    searchInput: '[data-testid="users-search-input"]',
    roleCheckbox: '[data-testid="user-create-role-checkbox"]',
    deleteDialog: '[data-testid="delete-user-dialog"]',
    confirmDeleteButton: '[data-testid="confirm-delete-user-button"]',
  },

  // Row-level trigger uses a dynamic per-row testid; constructed in the POM via row-relative locator
  resetPassword: {
    confirmDialog: '[data-testid="reset-password-dialog"]',
    confirmButton: '[data-testid="confirm-reset-password-button"]',
    resultDialog: '[data-testid="reset-password-result-dialog"]',
    newPasswordText: '[data-testid="new-password-text"]',
    copyButton: '[data-testid="copy-password-button"]',
  },

  // US-RA-020. Empty-state GAP: the empty <p> has no testid — assert empty via
  // expectRevokeAllButtonAbsent (revoke-all only renders when the list is non-empty).
  // Per-row entry is a dynamic row testid; resolved by the POM via suffix match.
  userSessions: {
    dialog: '[data-testid="user-sessions-dialog"]',
    revokeAllButton: '[data-testid="user-sessions-revoke-all-button"]',
    retryButton: '[data-testid="user-sessions-retry-button"]',
    revokeRowButton: (index: number) =>
      `[data-testid="user-sessions-table-${index}-revoke-button"]`,
    revokeConfirmDialog: '[data-testid="user-sessions-revoke-confirm-dialog"]',
    revokeCancelButton: '[data-testid="user-sessions-revoke-cancel-button"]',
    revokeConfirmButton: '[data-testid="user-sessions-revoke-confirm-button"]',
    revokeAllConfirmDialog:
      '[data-testid="user-sessions-revoke-all-confirm-dialog"]',
    revokeAllCancelButton:
      '[data-testid="user-sessions-revoke-all-cancel-button"]',
    revokeAllConfirmButton:
      '[data-testid="user-sessions-revoke-all-confirm-button"]',
  },

  accessControl: {
    tabs: '[data-testid="access-control-tabs"]',
    tabRoles: '[data-testid="access-control-tab-roles"]',
    tabPermissions: '[data-testid="access-control-tab-permissions"]',
  },

  roles: {
    container: '[data-testid="roles-page"]',
    heading: '[data-testid="roles-heading"]',
    workspace: '[data-testid="roles-workspace"]',
    list: '[data-testid="role-list"]',
    detailPanel: '[data-testid="role-detail-panel"]',
    permissionMatrix: '[data-testid="role-permission-matrix"]',
    saveBar: '[data-testid="role-permissions-save-bar"]',
    savePermissionsButton: '[data-testid="role-permissions-save-button"]',
    resetPermissionsButton: '[data-testid="role-permissions-reset-button"]',
    addButton: '[data-testid="role-create-button"]',
    createNameInput: '[data-testid="role-create-name-input"]',
    createDescriptionInput: '[data-testid="role-create-description-input"]',
    createSubmitButton: '[data-testid="role-create-submit-button"]',
    editNameInput: '[data-testid="role-edit-name-input"]',
    editDescriptionInput: '[data-testid="role-edit-description-input"]',
    editSubmitButton: '[data-testid="role-edit-submit-button"]',
  },

  permissions: {
    container: '[data-testid="permissions-page"]',
    heading: '[data-testid="permissions-heading"]',
    table: '[data-testid="permissions-table"]',
    addButton: '[data-testid="permission-create-button"]',
    createResourceInput: '[data-testid="permission-create-resource-input"]',
    createActionInput: '[data-testid="permission-create-action-input"]',
    createDescriptionInput:
      '[data-testid="permission-create-description-input"]',
    createSubmitButton: '[data-testid="permission-create-submit-button"]',
    editResourceInput: '[data-testid="permission-edit-resource-input"]',
    editActionInput: '[data-testid="permission-edit-action-input"]',
    editDescriptionInput: '[data-testid="permission-edit-description-input"]',
    editSubmitButton: '[data-testid="permission-edit-submit-button"]',
  },

  realms: {
    container: '[data-testid="realms-page"]',
    heading: '[data-testid="realms-heading"]',
    table: '[data-testid="realms-table"]',
    addButton:
      '[data-testid="add-realm-button"], [data-testid="create-realm-button"]',
  },

  profile: {
    container: '[data-testid="profile-page"]',
    heading: '[data-testid="profile-heading"]',
    sidebarContainer: '[data-testid="profile-sidebar"]',
    menuProfile: '[data-testid="profile-menu-profile"]',
    menuSecurity: '[data-testid="profile-menu-security"]',
    logoutButton: '[data-testid="profile-logout-button"]',
    headerContainer: '[data-testid="profile-header"]',
    emailField: '[data-testid="profile-email"]',
    nicknameField: '[data-testid="profile-nickname"]',
    nicknameInput: '[data-testid="nickname-input"]',
    statusField: '[data-testid="profile-status"]',
    nicknameSaveButton: '[data-testid="nickname-save-button"]',
    changePasswordHeading: '[data-testid="change-password-heading"]',
    oldPasswordInput: '[data-testid="change-password-old-input"]',
    newPasswordInput: '[data-testid="change-password-new-input"]',
    confirmPasswordInput: '[data-testid="change-password-confirm-input"]',
    changePasswordSubmitButton: '[data-testid="change-password-submit-button"]',
  },

  changeEmail: {
    emailDisplay: '[data-testid="email-display"]',
    entryButton: '[data-testid="change-email-button"]',
    unavailableNote: '[data-testid="change-email-unavailable-note"]',
    dialog: '[data-testid="change-email-dialog"]',
    dialogTitle: '[data-testid="change-email-dialog-title"]',
    factorPasswordRadio: '[data-testid="change-email-factor-password-radio"]',
    factorTotpRadio: '[data-testid="change-email-factor-totp-radio"]',
    factorPasskeyRadio: '[data-testid="change-email-factor-passkey-radio"]',
    passwordInput: '[data-testid="change-email-password-input"]',
    totpInput: '[data-testid="change-email-totp-input"]',
    passkeyButton: '[data-testid="change-email-passkey-button"]',
    verifyButton: '[data-testid="change-email-verify-button"]',
    newEmailInput: '[data-testid="change-email-new-email-input"]',
    submitButton: '[data-testid="change-email-submit-button"]',
    errorMessage: '[data-testid="change-email-error-message"]',
    sentPanel: '[data-testid="change-email-sent-panel"]',
    resendButton: '[data-testid="change-email-resend-button"]',
    cancelButton: '[data-testid="change-email-cancel-button"]',
    confirmCard: '[data-testid="change-email-confirm-card"]',
    confirmTitle: '[data-testid="change-email-confirm-title"]',
    confirmLoading: '[data-testid="change-email-confirm-loading"]',
    confirmSuccess: '[data-testid="change-email-confirm-success"]',
    confirmError: '[data-testid="change-email-confirm-error"]',
    confirmRetryButton: '[data-testid="change-email-confirm-retry-button"]',
    confirmBackLink: '[data-testid="change-email-confirm-back-link"]',
  },

  security: {
    pageTitle: '[data-testid="security-page-title"]',
    passwordSectionTitle: '[data-testid="password-section-title"]',
    totpSectionTitle: '[data-testid="totp-section-title"]',
    totpStatusCard: '[data-testid="totp-status-card"]',
    totpStatusCardEnabled: '[data-testid="totp-status-card-enabled"]',
    totpEnableButton: '[data-testid="totp-enable-button"]',
    totpDisableButton: '[data-testid="totp-disable-button"]',
    totpRegenerateButton: '[data-testid="totp-regenerate-button"]',
    totpSetupPage: '[data-testid="totp-setup-page"]',
    totpSetupPageTitle: '[data-testid="totp-setup-page-title"]',
    totpSetupPageDescription: '[data-testid="totp-setup-page-description"]',
    totpSetupBackToSecurity: '[data-testid="totp-setup-back-to-security"]',
    totpSetupStepPassword: '[data-testid="totp-setup-step-password"]',
    totpSetupPasswordInput: '[data-testid="totp-setup-password-input"]',
    totpSetupGenerateButton: '[data-testid="totp-setup-generate-button"]',
    totpPasswordError: '[data-testid="totp-password-error"]',
    totpSetupStepQRCode: '[data-testid="totp-setup-step-qr-code"]',
    totpQRCodeContainer: '[data-testid="totp-qr-code-container"]',
    totpQRCode: '[data-testid="totp-qr-code"]',
    totpSecretKey: '[data-testid="totp-qr-code-container"]',
    totpSetupBackButton: '[data-testid="totp-setup-back-button"]',
    totpSetupNextButton: '[data-testid="totp-setup-next-button"]',
    totpSetupStepVerify: '[data-testid="totp-setup-step-verify"]',
    totpOtpInput: '[data-testid="totp-otp-input"]',
    totpOtpDigit: (index: number) => `[data-testid="totp-otp-digit-${index}"]`,
    totpVerifyBackButton: '[data-testid="totp-verify-back-button"]',
    totpVerifySubmitButton: '[data-testid="totp-verify-submit-button"]',
    totpVerifyLoading: '[data-testid="totp-verify-loading"]',
    totpSavedBackupCodesCheckbox:
      '[data-testid="totp-saved-backup-codes-checkbox"]',
    totpSavedBackupCodesLabel: '[data-testid="totp-saved-backup-codes-label"]',
    totpDisablePasswordInput: '[data-testid="totp-disable-password-input"]',
    totpDisableCancelButton: '[data-testid="totp-disable-cancel-button"]',
    totpDisableSubmitButton: '[data-testid="totp-disable-submit-button"]',
    totpRegeneratePasswordInput:
      '[data-testid="totp-regenerate-password-input"]',
    totpRegenerateCancelButton: '[data-testid="totp-regenerate-cancel-button"]',
    backupCodesCopyAllButton: '[data-testid="backup-codes-copy-all-button"]',
    backupCode: (index: number) => `[data-testid="backup-code-${index}"]`,
    totpEnabledAt: '[data-testid="totp-enabled-at"]',
    totpLastVerifiedAt: '[data-testid="totp-last-verified-at"]',
    totpRemainingBackupCodes: '[data-testid="totp-remaining-backup-codes"]',
  },

  clientApps: {
    page: '[data-testid="client-apps-page"]',
    heading: '[data-testid="client-apps-heading"]',
    table: '[data-testid="client-apps-table"]',
    addButton: '[data-testid="add-client-app-button"]',
    searchInput: '[data-testid="client-apps-search-input"]',
    rowByIndex: (index: number) => `[data-testid="client-app-row-${index}"]`,
    row: (appId: string) => `[data-app-id="${appId}"]`,
    rowByClientId: (clientId: string) => `[data-client-id="${clientId}"]`,
    editButton: (appId: string) =>
      `[data-app-id="${appId}"] [data-testid="edit-client-app-button"]`,
    deleteButton: (appId: string) =>
      `[data-app-id="${appId}"] [data-testid="delete-client-app-button"]`,
    enabledSwitch: (appId: string) =>
      `[data-app-id="${appId}"] [data-testid="client-app-enabled-switch"]`,
    statusBadge: (appId: string) =>
      `[data-app-id="${appId}"] [data-testid="client-app-status-badge"]`,
    builtinBadge: (appId: string) =>
      `[data-app-id="${appId}"] [data-testid="builtin-badge"]`,
    mcpHint: (appId: string) =>
      `[data-app-id="${appId}"] [data-testid="client-app-mcp-hint"]`,
    statusError: (appId: string) =>
      `[data-app-id="${appId}"] [data-testid="client-app-status-error"]`,
    statusRetryButton: (appId: string) =>
      `[data-app-id="${appId}"] [data-testid="client-app-status-retry-button"]`,
    refetchErrorBanner: '[data-testid="client-apps-refetch-error"]',
  },

  // Direct-link protected state for the built-in MCP client's edit page
  clientAppMcpProtected: {
    page: '[data-testid="client-app-mcp-protected"]',
    backButton: '[data-testid="client-app-mcp-back-button"]',
  },

  clientAppForm: {
    page: '[data-testid="client-app-form-page"]',
    pageTitle: '[data-testid="page-title"]',
    tabBasic: '[data-testid="tab-basic"]',
    tabRedirectUris: '[data-testid="tab-redirect-uris"]',
    tabSecurity: '[data-testid="tab-security"]',
    tabAppearance: '[data-testid="tab-appearance"]',
    clientIdInput: '[data-testid="client-id-input"]',
    clientIdDisplay: '[data-testid="client-id-display"]',
    nameInput: '[data-testid="client-app-name-input"]',
    descriptionInput: '[data-testid="client-app-description-input"]',
    redirectUrisInput: '[data-testid="redirect-uris-input-field"]',
    enabledSwitch: '[data-testid="client-app-enabled-switch"]',
    sessionTtlInput: '[data-testid="browser-refresh-ttl-input"]',
    sessionTtlPreset: (label: string) =>
      `[data-testid="browser-refresh-ttl-preset-${label}"]`,
    sessionRenewalTtlInput: '[data-testid="session-renewal-ttl-input"]',
    deviceCodeGrantSwitch: '[data-testid="device-code-grant-switch"]',
    regenerateSecretSwitch: '[data-testid="regenerate-secret-switch"]',
    // US-SP-007 phone policy block (client-app-form-page.tsx Security tab)
    phonePolicySection: '[data-testid="client-app-phone-policy-section"]',
    phonePolicySelect: '[data-testid="client-app-phone-policy-select"]',
    phonePolicyOption: (policy: string) =>
      `[data-testid="client-app-phone-policy-option-${policy}"]`,
    allowPhoneReadSwitch: '[data-testid="client-app-allow-phone-read-switch"]',
    defaultLocaleInput: '[data-testid="client-app-default-locale-input"]',
    iconUrlInput: '[data-testid="icon-url-input"]',
    cancelButton: '[data-testid="cancel-button"]',
    submitButton: '[data-testid="submit-button"]',
    secretResultDialog: '[data-testid="client-app-secret-dialog"]',
  },

  apiKeys: {
    page: '[data-testid="api-keys-page"]',
    heading: '[data-testid="api-keys-heading"]',
    table: '[data-testid="api-keys-table"]',
    addButton: '[data-testid="add-api-key-button"]',
    name: '[data-testid="api-key-name"]',
    enabledSwitch: '[data-testid="api-key-enabled-switch"]',
    statusBadge: '[data-testid="api-key-status-badge"]',
    expires: '[data-testid="api-key-expires"]',
    lastUsed: '[data-testid="api-key-last-used"]',
    clientApp: '[data-testid="api-key-client-app"]',
    editButton: '[data-testid="edit-api-key-button"]',
    deleteButton: '[data-testid="delete-api-key-button"]',
    rolesCell: '[data-testid="api-key-roles-cell"]',
    rolesOverflow: '[data-testid="api-key-roles-overflow"]',
    manageRolesButton: '[data-testid="manage-api-key-roles-button"]',
  },

  apiKeyForm: {
    page: '[data-testid="api-key-form-page"]',
    pageTitle: '[data-testid="page-title"]',
    backButton: '[data-testid="api-key-form-back-button"]',
    nameInput: '[data-testid="api-key-name-input"]',
    clientAppSelectorTrigger: '[data-testid="client-app-selector-trigger"]',
    clientAppSelectorSearch: '[data-testid="client-app-selector-search"]',
    clientAppSelectorItem: (appId: string) =>
      `[data-testid="client-app-selector-item-${appId}"]`,
    clientAppSelectorItemAny: '[data-testid^="client-app-selector-item-"]',
    enabledSwitch: '[data-testid="api-key-enabled-switch"]',
    expiresAtInput: '[data-testid="api-key-expires-at-input"]',
    expiresAtClearButton: '[data-testid="api-key-expires-at-clear-button"]',
    cancelButton: '[data-testid="cancel-button"]',
    submitButton: '[data-testid="submit-button"]',
  },

  apiKeyReveal: {
    page: '[data-testid="api-key-reveal-page"]',
    pageTitle: '[data-testid="page-title"]',
    backButton: '[data-testid="api-key-reveal-back-button"]',
    keyValue: '[data-testid="api-key-reveal-value"]',
    copyButton: '[data-testid="copy-api-key-button"]',
    doneButton: '[data-testid="api-key-reveal-done-button"]',
  },

  apiKeyDelete: {
    dialog: '[data-testid="delete-confirmation-dialog"]',
    cancelButton: '[data-testid="cancel-delete-button"]',
    confirmButton: '[data-testid="confirm-delete-button"]',
  },

  apiKeyRoles: {
    dialogContent: '[data-testid="api-key-roles-dialog-content"]',
    dialogTitle: '[data-testid="api-key-roles-dialog-title"]',
    dialogName: '[data-testid="api-key-roles-dialog-name"]',
    dialogClose: '[data-testid="api-key-roles-dialog-close"]',
    roleSelectorTrigger: '[data-testid="role-selector-trigger"]',
    roleSelectorSearch: '[data-testid="role-selector-search"]',
    roleSelectorItem: (roleId: string) =>
      `[data-testid="role-selector-item-${roleId}"]`,
  },

  webhooks: {
    page: '[data-testid="webhooks-page"]',
    heading: '[data-testid="webhooks-heading"]',
    table: '[data-testid="webhooks-table"]',
    addButton: '[data-testid="add-webhook-button"]',
    endpointUrl: '[data-testid="webhook-endpoint-url"]',
    categories: '[data-testid="webhook-categories"]',
    statusBadge: '[data-testid="webhook-status-badge"]',
    secretHint: '[data-testid="webhook-secret-hint"]',
    editButton: '[data-testid="edit-webhook-button"]',
    disableButton: '[data-testid="webhook-disable-button"]',
    enableButton: '[data-testid="webhook-enable-button"]',
    resumeButton: '[data-testid="webhook-resume-button"]',
    rotateSecretButton: '[data-testid="rotate-webhook-secret-button"]',
    deleteButton: '[data-testid="delete-webhook-button"]',
  },

  webhookForm: {
    page: '[data-testid="webhook-form-page"]',
    pageTitle: '[data-testid="page-title"]',
    backButton: '[data-testid="webhook-form-back-button"]',
    endpointUrlInput: '[data-testid="webhook-endpoint-url-input"]',
    endpointUrlError: '[data-testid="webhook-endpoint-url-error"]',
    // The form writes the category with underscores replaced by dashes
    categoryCheckbox: (category: string) =>
      `[data-testid="webhook-category-checkbox-${category.replace(/_/g, '-')}"]`,
    categoriesError: '[data-testid="webhook-categories-error"]',
    // The edit form repeats the list row's status badge and secret hint
    statusBadge: '[data-testid="webhook-status-badge"]',
    secretHint: '[data-testid="webhook-secret-hint"]',
    cancelButton: '[data-testid="webhook-cancel-button"]',
    saveButton: '[data-testid="webhook-save-button"]',
  },

  webhookReveal: {
    page: '[data-testid="webhook-secret-reveal-page"]',
    pageTitle: '[data-testid="page-title"]',
    backButton: '[data-testid="webhook-secret-reveal-back-button"]',
    secretValue: '[data-testid="webhook-secret-reveal-value"]',
    copyButton: '[data-testid="copy-webhook-secret-button"]',
    doneButton: '[data-testid="webhook-secret-reveal-done-button"]',
  },

  webhookRotateSecret: {
    dialog: '[data-testid="rotate-webhook-secret-dialog"]',
    cancelButton: '[data-testid="cancel-rotate-webhook-secret-button"]',
    confirmButton: '[data-testid="confirm-rotate-webhook-secret-button"]',
  },

  webhookDelete: {
    dialog: '[data-testid="delete-webhook-confirm-dialog"]',
    cancelButton: '[data-testid="cancel-delete-webhook-button"]',
    confirmButton: '[data-testid="confirm-delete-webhook-button"]',
  },

  /**
   * Common Component Selectors
   */
  common: {
    dialog: '[data-testid="dialog"]',
    dialogTitle: '[data-testid="dialog-title"]',
    dialogContent: '[data-testid="dialog-content"]',
    dialogCloseButton: '[data-testid="dialog-close-button"]',
    dialogCancelButton: '[data-testid="dialog-cancel-button"]',
    dialogSubmitButton: '[data-testid="dialog-submit-button"]',

    form: '[data-testid="form"]',
    formEmailInput: '[data-testid="email-input"]',
    formPasswordInput: '[data-testid="password-input"]',
    formNicknameInput: '[data-testid="nickname-input"]',
    formNameInput: '[data-testid="name-input"]',

    toast: '[data-testid="toast"], [data-sonner-toast]',
    toastMessage:
      '[data-testid="toast-message"], [data-sonner-toast] [data-description]',
    successMessage:
      '[data-testid="success-message"], [data-sonner-toast].success',
    errorMessage: '[data-testid="error-message"], [data-sonner-toast].error',

    loading: '[data-testid="loading"]',
    spinner: '[data-testid="spinner"]',
  },

  subscriptionHistory: {
    page: '[data-testid="subscription-history-page"]',
    filterContainer: '[data-testid="subscription-history-filter"]',
    listContainer: '[data-testid="subscription-history-list"]',
    backButton: '[data-testid="back-button"]',
    filterUserId: '[data-testid="filter-user-id"]',
    filterPlan: '[data-testid="filter-plan"]',
    filterEventType: '[data-testid="filter-event-type"]',
    filterStatus: '[data-testid="filter-status"]',
    filterFromDate: '[data-testid="filter-from-date"]',
    filterToDate: '[data-testid="filter-to-date"]',
    filterSortBy: '[data-testid="filter-sort-by"]',
    filterSortOrder: '[data-testid="filter-sort-order"]',
    resetFilterButton: '[data-testid="reset-filter-button"]',
    applyFilterButton: '[data-testid="apply-filter-button"]',
    historyRow: (index: number) => `[data-testid="history-row-${index}"]`,
    previousPageButton: '[data-testid="previous-page-button"]',
    nextPageButton: '[data-testid="next-page-button"]',
  },

  subscriptionDetailHistory: {
    page: '[data-testid="subscription-detail-history-page"]',
    timelineContainer: '[data-testid="subscription-timeline"]',
    timelineLoading: '[data-testid="timeline-loading"]',
    timelineEmpty: '[data-testid="timeline-empty"]',
    backButton: '[data-testid="back-button"]',
    timelineEvent: (index: number) => `[data-testid="timeline-event-${index}"]`,
    viewEventDetailsButton: (index: number) =>
      `[data-testid="view-event-details-${index}"]`,
    eventDetailDialog: '[data-testid="event-detail-dialog"]',
    eventBadge: (
      type:
        | "created"
        | "upgraded"
        | "downgraded"
        | "canceled"
        | "renewed"
        | "reactivated"
        | "expired",
    ) => `[data-testid="event-badge-${type}"]`,
  },

  billing: {
    page: '[data-testid="billing-page"]',
    navEntitlementMappings: '[data-testid="billing-nav-entitlement-mappings"]',
    navSubscriptions: '[data-testid="billing-nav-subscriptions"]',
  },

  adminSubscriptionList: {
    page: '[data-testid="admin-subscription-list-page"]',
    heading: '[data-testid="admin-subscription-list-heading"]',
    table: '[data-testid="admin-subscription-list-table"]',
    entitlementKeyFilterInput: '[data-testid="entitlement-key-filter-input"]',
    statusFilterSelect: '[data-testid="status-filter-select"]',
    paymentProviderFilterSelect: '[data-testid="payment-provider-filter-select"]',
    subscriptionRow: (id: string) => `[data-testid="subscription-row-${id}"]`,
    firstSubscriptionRow: () => '[data-testid^="subscription-row-"]',
    emptyState: '[data-testid="admin-subscription-list-empty-state"]',
    pagination: '[data-testid="admin-subscription-list-pagination"]',
  },

  paymentOrders: {
    page: '[data-testid="payment-orders"]',
    searchInput: '[data-testid="orders-search-input"]',
    providerSelect: '[data-testid="orders-provider-select"]',
    statusSelect: '[data-testid="orders-status-select"]',
    refundedCheckbox: '[data-testid="orders-refunded-checkbox"]',
    searchButton: '[data-testid="orders-search-button"]',
    resetButton: '[data-testid="orders-reset-button"]',
    table: '[data-testid="orders-table"]',
    empty: '[data-testid="orders-empty"]',
    // Row testid embeds the order id, so a prefix match is the only id-free "table has rows" handle
    anyRow: '[data-testid^="orders-row-"]',
    orderRow: (orderId: string) => `[data-testid="orders-row-${orderId}"]`,
    detailsButton: (orderId: string) => `[data-testid="orders-details-${orderId}"]`,
    detailDialog: '[data-testid="orders-detail-dialog"]',
    section: (key: 'refunds' | 'grants' | 'roles' | 'subscriptions' | 'invoices') =>
      `[data-testid="orders-section-${key}"]`,
    // Entry lives in the Transactions sidebar group (collapsed by default — expand first)
    sidebarGroupTrigger: '[data-testid="sidebar-menu-transactions"]',
    sidebarMenu: '[data-testid="sidebar-menu-payment-orders"]',
  },

  pointsAdmin: {
    accountsPage: '[data-testid="points-wallets-page"]',
    heading: 'h1:has-text("Points Management")',
    accountsSection: '[data-testid="points-wallets-page"]',
    accountsTable: '[data-testid="points-wallets-page"]',
    accountsSearch: '[data-testid="wallets-search-input"]',
    accountRow: (userId: string) => `[data-testid="wallet-row-${userId}"]`,
    firstAccountRow: () => '[data-testid^="wallet-row-"]',
    transactionsSection:
      '[data-testid="transaction-history-table"], [data-testid="no-transactions"]',
    transactionsTable: '[data-testid="transaction-history-table"]',
    transactionRow: (index: number) =>
      `[data-testid="transaction-row-${index}"]`,
    transactionType: (index: number) =>
      `[data-testid="transaction-type-${index}"]`,
    transactionAmount: (index: number) =>
      `[data-testid="transaction-amount-${index}"]`,
    transactionBalance: (index: number) =>
      `[data-testid="transaction-balance-${index}"]`,
    transactionDescription: (index: number) =>
      `[data-testid="transaction-description-${index}"]`,
    transactionTime: (index: number) =>
      `[data-testid="transaction-time-${index}"]`,
    transactionFilters: '[data-testid="transaction-filters"]',
    filterType: '[data-testid="filter-transaction-type"]',
    filterStartTime: '[data-testid="filter-from-date"]',
    filterEndTime: '[data-testid="filter-to-date"]',
    filterClientApp: '[data-testid="filter-client-app"]',
    resetFiltersButton: '[data-testid="clear-filters-button"]',
    applyFiltersButton: '[data-testid="apply-filters-button"]',
    // US-CB cross-tenant bucket view: rows keyed by (userId, bucketId); bucket
    // filter Select + cross-bucket total card rendered above the list
    walletRowByBucket: (userId: string, bucketId: string) =>
      `[data-testid="admin-wallet-row-${userId}-${bucketId}"]`,
    bucketFilter: '[data-testid="admin-wallets-bucket-filter"]',
    crossBucketTotal: '[data-testid="admin-wallets-cross-bucket-total"]',
  },
  pointsUser: {
    page: '[data-testid="user-points-page"]',
    heading: 'h1:has-text("My Points")',
    balanceCard: '[data-testid="points-balance-card"]',
    balanceAmount: '[data-testid="points-balance"]',
    accountStatus: '[data-testid="points-wallet-status"]',
    // Rendered when the user holds NO points buckets at all — distinct from
    // pointsUsageDashboard.emptyState, which renders inside a bucket card
    balanceEmpty: '[data-testid="points-balance-empty"]',
    // Bucket-aware UI renders one points-balance-card-${bucketId} per held bucket; the flat
    // testid above only matches the loading skeleton or a null-bucket fallback card.
    // Use this prefix for "at least one balance card", balanceCardByBucket for a specific one
    firstBalanceCard: '[data-testid^="points-balance-card-"]',
    // US-CB-005: per-bucket card + per-type chip + cross-bucket total (>=2 buckets held)
    balanceCardByBucket: (bucketId: string) =>
      `[data-testid="points-balance-card-${bucketId}"]`,
    balanceCardDisabledBadge: (bucketId: string) =>
      `[data-testid="points-balance-card-disabled-${bucketId}"]`,
    balanceTotalByBucket: (bucketId: string) =>
      `[data-testid="points-balance-total-${bucketId}"]`,
    balanceType: (bucketId: string, typeKey: string) =>
      `[data-testid="points-balance-type-${bucketId}-${typeKey}"]`,
    crossBucketTotal: '[data-testid="user-points-cross-bucket-total"]',
    // US-CB-006: no header testid — assert on per-row bucket cells
    transactionBucketCell: (rowIndex: number) =>
      `[data-testid="transaction-bucket-${rowIndex}"]`,
    filterBucket: '[data-testid="filter-bucket"]',
    transactionsSection:
      '[data-testid="transaction-history-table"], [data-testid="no-transactions"]',
    transactionsTable: '[data-testid="transaction-history-table"]',
    transactionRow: (index: number) =>
      `[data-testid="transaction-row-${index}"]`,
    transactionType: (index: number) =>
      `[data-testid="transaction-type-${index}"]`,
    transactionAmount: (index: number) =>
      `[data-testid="transaction-amount-${index}"]`,
    transactionDescription: (index: number) =>
      `[data-testid="transaction-description-${index}"]`,
    transactionTime: (index: number) =>
      `[data-testid="transaction-time-${index}"]`,
    filterType: '[data-testid="filter-transaction-type"]',
    filterStartTime: '[data-testid="filter-from-date"]',
    filterEndTime: '[data-testid="filter-to-date"]',
    resetFiltersButton: '[data-testid="clear-filters-button"]',
    applyFiltersButton: '[data-testid="apply-filters-button"]',
    firstTransactionRow: () => '[data-testid^="transaction-row-"]',
  },

  grantPoints: {
    grantPointsButton: '[data-testid="grant-points-button"]',
    formDialog: '[data-testid="grant-points-form-dialog"]',
    userSearchInput: '[data-testid="grant-points-user-search-input"] input',
    amountInput: '[data-testid="grant-points-amount-input"]',
    validityDaysInput: '[data-testid="grant-points-validity-days-input"]',
    permanentToggle: '[data-testid="grant-points-permanent-toggle"]',
    reasonInput: '[data-testid="grant-points-reason-input"]',
    cancelButton: '[data-testid="grant-points-cancel-button"]',
    submitButton: '[data-testid="grant-points-submit-button"]',
    confirmDialog: '[data-testid="grant-points-confirm-dialog"]',
    confirmButton: '[data-testid="grant-points-confirm-button"]',
    errorMessage: '[data-testid="grant-points-error-message"]',
    // Target Bucket Select (US-CB: bucketId is required)
    bucketSelect: '[data-testid="grant-points-bucket-select"]',
  },

  points: {
    registrationBonusPointsInput:
      '[data-testid="registration-bonus-points-input"]',
    freePeriodicPointsAmountInput:
      '[data-testid="free-periodic-points-amount-input"]',
    freePeriodicGrantPeriodTypeSelect:
      '[data-testid="grant-period-type-select"]',
    freePeriodicValidityDaysInput:
      '[data-testid="free-periodic-validity-days-input"]',
    saveButton: '[data-testid="save-config-button"]',
    successMessage: '[data-testid="success-message"]',
    errorMessage: '[data-testid="error-message"]',

    totalFreeUsers: '[data-testid="total-free-users"]',
    activeFreeUsers: '[data-testid="active-free-users"]',
    upgradeRate: '[data-testid="upgrade-rate"]',
    userGrowthChart: '[data-testid="user-growth-chart"]',
    pointsGrantedChart: '[data-testid="points-granted-chart"]',
    upgradeRateChart: '[data-testid="upgrade-rate-chart"]',
    dateRangeFilter: '[data-testid="date-range-filter"]',
    userSearch: '[data-testid="user-search"]',

    expiryWarning: '[data-testid="expiry-warning"]',
  },

  registration: {
    card: '[data-testid="register-card"]',
    title: '[data-testid="register-title"]',
    emailInput: '[data-testid="register-email-input"]',
    passwordInput: '[data-testid="register-password-input"]',
    confirmPasswordInput: '[data-testid="register-confirm-password-input"]',
    nicknameInput: '[data-testid="register-nickname-input"]',
    registerButton: '[data-testid="register-submit-button"]',
    turnstileContainer: '.turnstile-widget-container',
  },

  // Admin-realm-hosted public self-service realm signup (DEC-realm-create-001). Mirrors the
  // `registration` block: signup labels are i18n-derived; states asserted across locales
  platformSignup: {
    card: '[data-testid="signup-card"]',
    title: '[data-testid="signup-title"]',
    subtitle: '[data-testid="signup-subtitle"]',
    realmNameInput: '[data-testid="signup-realm-name-input"]',
    realmSlugInput: '[data-testid="signup-realm-slug-input"]',
    emailInput: '[data-testid="signup-email-input"]',
    passwordInput: '[data-testid="signup-password-input"]',
    submitButton: '[data-testid="signup-submit-button"]',
    // Fail-closed notice when the toggle is off or the status query fails (DEC-realm-create-013)
    disabledNotice: '[data-testid="signup-disabled-notice"]',
    loginLink: '[data-testid="login-link"]',
  },

  // Storefront login self-service CTA. Strictly fail-closed: rendered only on an explicit
  // enabled===true and never mounted outside the admin realm. Copy is i18n-derived
  loginSignupCta: {
    block: '[data-testid="signup-cta-block"]',
    link: '[data-testid="signup-cta-link"]',
  },

  // First-login console guidance. The driver.js tour renders no testids —
  // `.herald-onboarding-popover` is the stable observable. Completion markers live in
  // localStorage `herald.onboarding.{realmId}.{userId}`; tests read/clear via page.evaluate
  onboarding: {
    welcomeDialog: '[data-testid="onboarding-welcome-dialog"]',
    welcomeDismissButton: '[data-testid="onboarding-welcome-dismiss-button"]',
    tourStartButton: '[data-testid="onboarding-tour-start-button"]',
    replayTourButton: '[data-testid="dashboard-replay-tour-button"]',
    tourPopover: '.herald-onboarding-popover',
    // Submenus the tour auto-expands; only verifiable in a real browser (jsdom nwsapi
    // cannot match testids containing "&")
    tourExpandedSubmenuProductsPayments: '[data-testid="sidebar-submenu-products-&-payments"]',
    tourExpandedSubmenuTransactions: '[data-testid="sidebar-submenu-transactions"]',
  },

  purchasePoints: {
    page: '[data-testid="purchase-points-page"]',
    stepIndicator: '[data-testid="purchase-step-indicator"]',
    backButton: '[data-testid="purchase-back-button"]',
    nextButton: '[data-testid="purchase-next-button"]',
    stepPackages: '[data-testid="purchase-step-packages"]',
    stepPayment: '[data-testid="purchase-step-payment"]',
    // Provider-bounce waiting panel ("do not pay twice") — shown instead of
    // stepProcessing on a bounce re-entry
    stepConfirming: '[data-testid="purchase-confirming"]',
    stepProcessing: '[data-testid="purchase-step-processing"]',
    stepComplete: '[data-testid="purchase-step-complete"]',
    // Terminal state for Failed/Cancelled/Expired attempts — repurchase entry is backToPlans, not Next
    stepUnsuccessful: '[data-testid="purchase-unsuccessful"]',
    backToPlans: '[data-testid="purchase-back-to-plans"]',
  },

  paymentMethodSelector: {
    container: '[data-testid="payment-method-selector"]',
    button: (platform: string) =>
      `[data-testid="payment-method-button-${platform}"]`,
    select: (platform: string) =>
      `[data-testid="payment-method-select-${platform}"]`,
    selected: (platform: string) =>
      `[data-testid="payment-method-selected-${platform}"]`,
  },

  paymentStatus: {
    container: '[data-testid="payment-status-display"]',
    pending: '[data-testid="payment-status-pending"]',
    requiresAction: '[data-testid="payment-status-requires-action"]',
    succeeded: '[data-testid="payment-status-succeeded"]',
    failed: '[data-testid="payment-status-failed"]',
    cancelled: '[data-testid="payment-status-cancelled"]',
    expired: '[data-testid="payment-status-expired"]',
    countdownTimer: '[data-testid="payment-countdown-timer"]',
    retryButton: '[data-testid="payment-retry-button"]',
    cancelButton: '[data-testid="payment-cancel-button"]',
  },

  paymentProviderUI: {
    redirectPrompt: '[data-testid="payment-redirect-prompt"]',
    redirectManualLink: '[data-testid="payment-redirect-manual-link"]',
    contextDegraded: '[data-testid="payment-context-degraded"]',
    cancelButton: '[data-testid="payment-cancel-button"]',
    countdownTimer: '[data-testid="payment-countdown-timer"]',
  },

  wechatQrPayment: {
    container: '[data-testid="wechat-qr-payment"]',
    code: '[data-testid="wechat-qr-code"]',
    countdown: '[data-testid="wechat-qr-countdown"]',
  },

  wechatJsapiPayment: {
    pending: '[data-testid="wechat-jsapi-pending"]',
    invokeButton: '[data-testid="wechat-jsapi-invoke-button"]',
    // fail and bridge_unavailable share the same destructive feedback region
    resultFail: '[data-testid="wechat-jsapi-result-fail"]',
  },

  wechatConfigForm: {
    page: '[data-testid="wechat-config-form-page"]',
    appIdInput: '[data-testid="wechat-app-id-input"]',
    privateKeyInput: '[data-testid="wechat-private-key-input"]',
    v3KeyInput: '[data-testid="wechat-v3-key-input"]',
    notifyUrlInput: '[data-testid="wechat-notify-url-input"]',
  },

  emailConfig: {
    emailTab: '[data-testid="email-tab"]',
    statusBadge: '[data-testid="email-config-status-badge"]',
    statusError: '[data-testid="email-status-error"]',
    providerResend: '[data-testid="email-provider-resend"]',
    providerSmtp: '[data-testid="email-provider-smtp"]',
    fromAddressInput: '[data-testid="email-from-address-input"]',
    resendApiKeyInput: '[data-testid="email-resend-api-key-input"]',
    smtpHostInput: '[data-testid="email-smtp-host-input"]',
    smtpPortInput: '[data-testid="email-smtp-port-input"]',
    smtpEncryptionSelect: '[data-testid="email-smtp-encryption-select"]',
    smtpUsernameInput: '[data-testid="email-smtp-username-input"]',
    smtpPasswordInput: '[data-testid="email-smtp-password-input"]',
    testRecipientInput: '[data-testid="email-test-recipient-input"]',
    testButton: '[data-testid="email-test-button"]',
    testError: '[data-testid="email-test-error"]',
    testSuccess: '[data-testid="email-test-success"]',
    saveButton: '[data-testid="email-save-button"]',
    saveError: '[data-testid="email-save-error"]',
  },

  // US-WL-001/002/003/004. The background-value Textarea ONLY renders when the background
  // type select is `image` or `gradient` (not `none`)
  whiteLabel: {
    tab: '[data-testid="white-label-tab"]',
    logoUrlInput: '[data-testid="white-label-logo-url"]',
    accentColorPicker: '[data-testid="white-label-accent-color-picker"]',
    accentColorInput: '[data-testid="white-label-accent-color"]',
    accentWarning: '[data-testid="white-label-accent-warning"]',
    backgroundTypeSelect: '[data-testid="white-label-background-type"]',
    backgroundValueTextarea: '[data-testid="white-label-background-value"]',
    footerTextInput: '[data-testid="white-label-footer-text"]',
    loginTitleInput: '[data-testid="white-label-login-title"]',
    loginSubtitleInput: '[data-testid="white-label-login-subtitle"]',
    registerTitleInput: '[data-testid="white-label-register-title"]',
    registerSubtitleInput: '[data-testid="white-label-register-subtitle"]',
    draftNotice: '[data-testid="white-label-draft-notice"]',
    saveDraftButton: '[data-testid="white-label-save-draft"]',
    publishButton: '[data-testid="white-label-publish"]',
    discardDraftButton: '[data-testid="white-label-discard-draft"]',
    restoreButton: '[data-testid="white-label-restore"]',
    restoreDialog: '[data-testid="white-label-restore-dialog"]',
    restoreConfirmButton: '[data-testid="white-label-restore-confirm"]',
    previewLoginTab: '[data-testid="white-label-preview-login"]',
    previewRegisterTab: '[data-testid="white-label-preview-register"]',
    previewLoginPanel: '[data-testid="white-label-preview-login-panel"]',
    previewRegisterPanel: '[data-testid="white-label-preview-register-panel"]',
  },

  settingsPage: {
    container: '[data-testid="settings-page"]',
  },

  // US-CD-001 (config save), US-CD-003 (authorize gate). Host→realm routing was reverted
  // 2026-07-09 and is NOT covered by these selectors.
  customDomain: {
    tab: '[data-testid="custom-domain-tab"]',
    hostnameInput: '[data-testid="custom-domain-hostname"]',
    cnameGuidance: '[data-testid="custom-domain-cname-guidance"]',
    statusCname: '[data-testid="custom-domain-status-cname"]',
    statusTls: '[data-testid="custom-domain-status-tls"]',
    refreshStatusButton: '[data-testid="custom-domain-refresh-status"]',
    saveButton: '[data-testid="custom-domain-save"]',
  },

  // `auth-brand-logo` renders only when logoUrl is present AND the image loaded; on load
  // failure it switches to `auth-brand-text`. Assert accent via the root's inline
  // --primary/--ring CSS vars, not via class.
  authBrand: {
    wrapper: '[data-testid="auth-brand-logo"], [data-testid="auth-brand-text"]',
    logo: '[data-testid="auth-brand-logo"]',
    text: '[data-testid="auth-brand-text"]',
    footer: '[data-testid="auth-brand-footer"]',
  },

  // Mounted only for realmId === 'admin' (DEC-realm-create-001/009); switch testid from
  // ConfigSwitchField `${id}-switch`. Fail-closed default false (DEC-013).
  platformSignupConfig: {
    tab: '[data-testid="platform-signup-tab"]',
    switch: '[data-testid="platform-signup-switch"]',
    saveButton: '[data-testid="platform-signup-save-button"]',
  },

  // `points-window-resets-in-*` intentionally omitted — read the resets-in copy from
  // within points-window-row-*
  pointsUsageDashboard: {
    page: '[data-testid="points-usage-dashboard"], [data-testid^="points-usage-dashboard-"]',
    spendableNow: '[data-testid="points-spendable-now"]',
    spendableFormula: '[data-testid="points-spendable-formula"]',
    windowRow: (bucketId: string, winKey: string) =>
      `[data-testid="points-window-row-${bucketId}-${winKey}"]`,
    windowBar: (bucketId: string, winKey: string) =>
      `[data-testid="points-window-bar-${bucketId}-${winKey}"]`,
    exhaustedAlert: '[data-testid="points-window-exhausted-alert"]',
    overspendTopupAlert: '[data-testid="points-overspend-topup-alert"]',
    insufficientAlert: '[data-testid="points-insufficient-alert"]',
    emptyState: '[data-testid="points-empty-state"]',
  },

  // Shared by entitlement-mapping (prefix 'quota-window') and realm default
  // free-periodic config (prefix 'realm-default-window'); saves owned by the hosting page
  pointsQuotaEditor: {
    editor: (prefix: string) => `[data-testid="${prefix}-editor"]`,
    impactAlert: (prefix: string) => `[data-testid="${prefix}-impact-alert"]`,
    emptyRow: (prefix: string) => `[data-testid="${prefix}-empty-row"]`,
    row: (prefix: string, n: number) => `[data-testid="${prefix}-row-${n}"]`,
    lengthRow: (prefix: string, n: number) =>
      `[data-testid="${prefix}-length-row-${n}"]`,
    unitRow: (prefix: string, n: number) =>
      `[data-testid="${prefix}-unit-row-${n}"]`,
    limitRow: (prefix: string, n: number) =>
      `[data-testid="${prefix}-limit-row-${n}"]`,
    deleteRow: (prefix: string, n: number) =>
      `[data-testid="${prefix}-delete-row-${n}"]`,
    addButton: (prefix: string) => `[data-testid="${prefix}-add-button"]`,
    windowCap: (prefix: string) => `[data-testid="${prefix}-window-cap"]`,
    saveMappingButton: '[data-testid="save-mapping-button"]',
    saveConfigButton: '[data-testid="save-config-button"]',
  },

  pointRule: {
    list: '[data-testid="point-rule-list"]',
    row: (ruleId: string) => `[data-testid="point-rule-${ruleId}"]`,
    firstRow: '[data-testid^="point-rule-"]',
    addButton: '[data-testid="point-rule-add"]',
    bucketSelect: '[data-testid="point-rule-bucket"]',
    modeSelect: '[data-testid="point-rule-mode"]',
    trigger: (trigger: string) => `[data-testid="point-rule-trigger-${trigger}"]`,
    amountInput: (ruleId: string) => `[data-testid="point-rule-amount-${ruleId}"]`,
    validityInput: (ruleId: string) => `[data-testid="point-rule-validity-${ruleId}"]`,
    periodSelect: (ruleId: string) => `[data-testid="point-rule-period-${ruleId}"]`,
    enabledSwitch: (ruleId: string) => `[data-testid="point-rule-enabled-${ruleId}"]`,
    registrationRulesSave: '[data-testid="registration-rules-save"]',
  },

  purchasePointRule: {
    row: (ruleId: string) => `[data-testid="purchase-point-rule-${ruleId}"]`,
  },

  deviceVerification: {
    card: '[data-testid="device-verification-card"]',
    title: '[data-testid="device-verification-title"]',
    error: '[data-testid="device-verification-error"]',
    result: '[data-testid="device-verification-result"]',
    codeInput: '[data-testid="device-code-input"]',
    codeSubmit: '[data-testid="device-code-submit"]',
    authorizeButton: '[data-testid="device-authorize-button"]',
    denyButton: '[data-testid="device-deny-button"]',
  },

  // US-CB-001/002/003. LOUD NOTE: the sidebar testid `sidebar-menu-credit-buckets` is
  // i18n-derived and differs per locale — navigate by route, never by clicking that testid
  creditBucket: {
    directoryPage: '[data-testid="credit-buckets-directory-page"]',
    searchInput: '[data-testid="credit-bucket-search-input"]',
    newButton: '[data-testid="credit-bucket-new-button"]',
    emptyNewButton: '[data-testid="credit-bucket-empty-new-button"]',
    listItem: (bucketId: string) =>
      `[data-testid="credit-bucket-list-item-${bucketId}"]`,
    listItemDisabledBadge: (bucketId: string) =>
      `[data-testid="credit-bucket-list-item-${bucketId}-disabled-badge"]`,
    emptyState: '[data-testid="credit-buckets-empty-state"]',
    noSelection: '[data-testid="credit-buckets-no-selection"]',
    editor: '[data-testid="credit-bucket-editor"]',
    editorName: '[data-testid="credit-bucket-editor-name"]',
    editorBucketKey: '[data-testid="credit-bucket-editor-bucket-key"]',
    editorDescription: '[data-testid="credit-bucket-editor-description"]',
    editorEnabled: '[data-testid="credit-bucket-editor-enabled"]',
    // Read-only distribution-rule references block (edit mode only)
    editorRuleReferences: '[data-testid="credit-bucket-rule-references"]',
    editorSubmit: '[data-testid="credit-bucket-editor-submit"]',
    deleteButton: '[data-testid="credit-bucket-delete-button"]',
    deleteConfirmDialog: '[data-testid="delete-bucket-confirm-dialog"]',
    deleteErrorMessage: '[data-testid="delete-bucket-error-message"]',
    deleteConfirmButton: '[data-testid="delete-bucket-confirm-button"]',
    deleteCancelButton: '[data-testid="delete-bucket-cancel-button"]',
    overviewPage: '[data-testid="credit-bucket-overview-page"]',
    overviewToolbar: '[data-testid="credit-bucket-overview-toolbar"]',
    overviewTable: '[data-testid="credit-bucket-overview-table"]',
    overviewGrandTotal: '[data-testid="credit-bucket-overview-grandtotal"]',
    overviewGrandTotalByKey: (key: string) =>
      `[data-testid="credit-bucket-overview-grandtotal-${key}"]`,
    overviewColTotalByKey: (key: string) =>
      `[data-testid="credit-bucket-overview-col-total-${key}"]`,
    overviewRow: (bucketId: string) =>
      `[data-testid="credit-bucket-overview-row-${bucketId}"]`,
    overviewCell: (bucketId: string, key: string) =>
      `[data-testid="credit-bucket-overview-cell-${bucketId}-${key}"]`,
    overviewDisabled: (bucketId: string) =>
      `[data-testid="credit-bucket-overview-disabled-${bucketId}"]`,
    overviewRegistration: (bucketId: string) =>
      `[data-testid="credit-bucket-overview-registration-${bucketId}"]`,
    overviewDetail: (bucketId: string) =>
      `[data-testid="credit-bucket-overview-detail-${bucketId}"]`,
    overviewEmptyState: '[data-testid="credit-bucket-overview-empty-state"]',
    overviewEmptyCta: '[data-testid="credit-bucket-overview-empty-cta"]',
    coverageMultiselect: '[data-testid="bucket-coverage-multiselect"]',
    coverageMultiselectSearch: '[data-testid="bucket-coverage-multiselect-search"]',
    coverageMultiselectError: '[data-testid="bucket-coverage-multiselect-error"]',
    coverageMultiselectItem: (clientAppId: string) =>
      `[data-testid="bucket-coverage-multiselect-item-${clientAppId}"]`,
  },

  // price-edit-row testid suffix = externalPriceId (Stripe) ?? mappingId (Creem price-less);
  // fixtures mixing Stripe + Creem must account for this (see multi-price-seed-ids.ts).
  // ProtectedPriceConfirmDialog is Cancel-only: the 409 lock is backend-enforced — assert
  // the active-sub count, not a confirm action.
  multiPriceMapping: {
    page: '[data-testid="entitlement-mappings-page"]',
    heading: '[data-testid="entitlement-mappings-heading"]',
    readonlyPermBanner: '[data-testid="readonly-perm-banner"]',
    webhookPriceUnresolvedBanner: '[data-testid="webhook-price-unresolved-banner"]',
    emptyState: '[data-testid="entitlement-mappings-empty-state"]',
    // Leading span of the catalog status line is the formatted amount
    catalogStatus: () => '[data-testid^="catalog-status-"]',
    mappingProductList: '[data-testid="mapping-product-list"]',
    mappingProductRow: (productId: string) =>
      `[data-testid="mapping-product-row-${productId}"]`,
    firstMappingProductRow: () => '[data-testid^="mapping-product-row-"]',
    mappingDetailPanel: '[data-testid="mapping-detail-panel"]',
    detailHead: '[data-testid="detail-head"]',
    sharedKeyChip: (entitlementKey: string) =>
      `[data-testid="shared-key-chip-${entitlementKey}"]`,
    priceEditRow: (priceKey: string) => `[data-testid="price-edit-row-${priceKey}"]`,
    priceMetadataBlock: (priceKey: string) =>
      `[data-testid="price-metadata-block-${priceKey}"]`,
    metadataEntry: (scope: 'product' | 'price', key: string) =>
      `[data-testid="metadata-entry-${scope}-${key}"]`,
    priceBillingType: (priceKey: string) =>
      `[data-testid="price-billing-type-${priceKey}"]`,
    priceEnabledToggle: (priceKey: string) =>
      `[data-testid="price-enabled-toggle-${priceKey}"]`,
    saveMappingButton: '[data-testid="save-mapping-button"]',
    // provider-sync-button is a wrapper <div>; the clickable Button inside carries sync-button
    providerSyncButton: '[data-testid="provider-sync-button"]',
    syncButton: '[data-testid="sync-button"]',
    syncResultProducts: '[data-testid="sync-result-products"]',
    syncResultPrices: '[data-testid="sync-result-prices"]',
    protectedPriceConfirmDialog: '[data-testid="protected-price-confirm-dialog"]',
    protectedPriceActiveSubs: '[data-testid="protected-price-active-subs"]',
    protectedPriceConfirmCancel: '[data-testid="protected-price-confirm-cancel"]',
  },

  // Price-card testid is period-invariant: bare purchase-price-card-${priceId} (no -annual
  // suffix); the same priceId never appears in two grids. priceId = externalPriceId ??
  // mappingId. `priceGrid(period)` kept for call-site compatibility but IGNORES period —
  // prefer subscriptionsGrid.
  purchasePriceCard: {
    page: '[data-testid="purchase-points-page"]',
    noClientAppMessage: '[data-testid="no-client-app-message"]',
    subscriptionsGrid: '[data-testid="purchase-price-grid-subscriptions"]',
    priceGrid: (_period: 'month' | 'year') =>
      '[data-testid="purchase-price-grid-subscriptions"]',
    creditPacksGrid: '[data-testid="purchase-price-grid-credit-packs"]',
    priceCard: (priceId: string) =>
      `[data-testid="purchase-price-card-${priceId}"]`,
    priceCardReason: (priceId: string) =>
      `[data-testid="purchase-price-card-${priceId}-reason"]`,
    emptyState: '[data-testid="purchase-empty-state"]',
    nextButton: '[data-testid="purchase-next-button"]',
    backButton: '[data-testid="purchase-back-button"]',
  },

  // The switcher renders ONLY for switchable groups (all rows Stripe-priced AND >=2
  // currencies); degrade story = assert absence of `switch(slug)`. A switchable group renders
  // no price cards until a currency is picked (no default); `option()` takes an uppercase ISO
  // code (testid is lowercase, DEC-multiple_currency-012)
  purchaseCurrencyGroup: {
    entitlement: (slug: string) => `[data-testid="purchase-entitlement-${slug}"]`,
    switch: (slug: string) => `[data-testid="purchase-currency-switch-${slug}"]`,
    option: (slug: string, currency: string) =>
      `[data-testid="purchase-currency-option-${slug}-${currency.toLowerCase()}"]`,
    adaptivePricingNote: (slug: string) =>
      `[data-testid="purchase-adaptive-pricing-note-${slug}"]`,
  },

  // Keyed by the entitlement MAPPING id (not entitlement_key) so multiple prices under
  // one shared key each resolve their own checkout target
  stripeCheckoutButton: (mappingId: string) =>
    `[data-testid="stripe-checkout-button-${mappingId}"]`,

  purchaseHistory: {
    page: '[data-testid="purchase-records-page"]',
    list: '[data-testid="purchase-history-list"]',
    loading: '[data-testid="purchase-history-loading"]',
    empty: '[data-testid="purchase-history-empty"]',
    error: '[data-testid="purchase-history-error"]',
    item: (id: string) => `[data-testid="purchase-history-item-${id}"]`,
    detailsButton: (id: string) =>
      `[data-testid="purchase-history-details-button-${id}"]`,
    filterProvider: '[data-testid="filter-provider"]',
    filterStatus: '[data-testid="filter-status"]',
    filterFromDate: '[data-testid="filter-from-date"]',
    filterToDate: '[data-testid="filter-to-date"]',
    resetFiltersButton: '[data-testid="reset-filters-button"]',
    applyFiltersButton: '[data-testid="apply-filters-button"]',
  },

  legalConsent: {
    registerConsentCheckbox: '[data-testid="register-consent-checkbox"]',
    registerConsentError: '[data-testid="register-consent-error"]',
    termsOfServiceLink: '[data-testid="terms-of-service-link"]',
    privacyPolicyLink: '[data-testid="privacy-policy-link"]',

    agreementCard: '[data-testid="agreement-card"]',
    agreementTitle: '[data-testid="agreement-title"]',
    agreementVersion: '[data-testid="agreement-version"]',
    agreementEffectiveDate: '[data-testid="agreement-effective-date"]',
    agreementBody: '[data-testid="agreement-body"]',

    loginReconsentView: '[data-testid="login-reconsent-view"]',
    loginReconsentAgreement: (type: string) =>
      `[data-testid="login-reconsent-agreement-${type}"]`,
    loginReconsentAgreementVersion: (type: string) =>
      `[data-testid="login-reconsent-agreement-${type}-version"]`,
    loginAgreeAndContinueButton: '[data-testid="login-agree-and-continue-button"]',
    loginDeclineBackButton: '[data-testid="login-decline-back-button"]',
    loginConsentStatement: '[data-testid="login-consent-statement"]',

    reconsentDialogTitle: '[data-testid="reconsent-dialog-title"]',
    reconsentDialogDescription: '[data-testid="reconsent-dialog-description"]',
    reconsentAgreement: (type: string) => `[data-testid="reconsent-agreement-${type}"]`,
    reconsentAgreeButton: '[data-testid="reconsent-agree-button"]',
    reconsentLogoutButton: '[data-testid="reconsent-logout-button"]',

    legalTab: '[data-testid="legal-tab"]',
    legalAgreementsTab: '[data-testid="legal-agreements-tab"]',
    // US-RA-022: turns the realm's consent gate off
    legalConsentSwitchCard: '[data-testid="legal-consent-switch-card"]',
    legalConsentSwitch: '[data-testid="legal-consent-switch"]',
    legalConsentConfirmApply: '[data-testid="legal-consent-confirm-apply"]',
    legalConsentSwitchOffNotice: '[data-testid="legal-consent-switch-off-notice"]',
    legalAgreementCard: (type: string) => `[data-testid="legal-agreement-card-${type}"]`,
    legalAgreementTitle: (type: string) => `[data-testid="legal-agreement-title-${type}"]`,
    legalAgreementMeta: (type: string) => `[data-testid="legal-agreement-meta-${type}"]`,
    sourceBadge: (source: 'default' | 'custom') => `[data-testid="source-badge-${source}"]`,
    legalVersionLabelInput: (type: string) =>
      `[data-testid="legal-version-label-input-${type}"]`,
    legalContentEnInput: (type: string) =>
      `[data-testid="legal-content-en-input-${type}"]`,
    legalModeSelect: (type: string) => `[data-testid="legal-mode-select-${type}"]`,
    legalModeBadge: (mode: string) => `[data-testid="mode-badge-${mode}"]`,
    legalExternalUrlInput: (type: string) =>
      `[data-testid="legal-external-url-input-${type}"]`,
    legalPublishButton: (type: string) => `[data-testid="legal-publish-button-${type}"]`,
    legalSaveDraftButton: (type: string) => `[data-testid="legal-save-draft-button-${type}"]`,
    legalPreviewButton: (type: string) => `[data-testid="legal-preview-button-${type}"]`,
    legalPreviewDialog: (type: string) => `[data-testid="legal-preview-dialog-${type}"]`,
    legalDiscardDraftButton: (type: string) =>
      `[data-testid="legal-discard-draft-button-${type}"]`,
    legalDiscardDraftConfirmButton: (type: string) =>
      `[data-testid="legal-discard-draft-confirm-${type}"]`,
    legalRevertButton: (type: string) => `[data-testid="legal-revert-button-${type}"]`,
    legalRevertConfirmButton: (type: string) =>
      `[data-testid="legal-revert-confirm-${type}"]`,
    legalHistoryTable: (type: string) => `[data-testid="legal-history-table-${type}"]`,
    legalHistoryRow: (type: string, versionId: string) =>
      `[data-testid="legal-history-row-${type}-${versionId}"]`,

    deleteAccountOpenButton: '[data-testid="delete-account-open-button"]',
    deleteAccountDialog: '[data-testid="delete-account-dialog"]',
    deleteAccountDialogTitle: '[data-testid="delete-account-dialog-title"]',
    deleteAccountPasswordInput: '[data-testid="delete-account-password-input"]',
    deleteAccountSubmitButton: '[data-testid="delete-account-submit-button"]',
    deleteAccountCancelButton: '[data-testid="delete-account-cancel-button"]',
    deleteAccountErrorAlert: '[data-testid="delete-account-error-alert"]',
    deleteAccountErrorMessage: '[data-testid="delete-account-error-message"]',
  },

  // US-EO-001/002 (login flow), US-EO-003 (admin config). Toggle testid is `email-otp-toggle`
  // (NOT email-otp-login-toggle). Per-digit inputs email-otp-code-digit-0..5. NO consent
  // checkbox — consent is expressed by clicking email-otp-agree-and-continue-button.
  emailOtp: {
    loginRouteToggle: '[data-testid="email-otp-toggle"]',

    form: '[data-testid="email-otp-login-form"]',
    emailInput: '[data-testid="email-otp-email-input"]',
    sendButton: '[data-testid="email-otp-send-btn"]',
    codeInput: '[data-testid="email-otp-code-input"]',
    codeDigit: (index: number) => `[data-testid="email-otp-code-digit-${index}"]`,
    verifyButton: '[data-testid="email-otp-verify-btn"]',
    resendButton: '[data-testid="email-otp-resend-btn"]',
    resendCountdown: '[data-testid="email-otp-resend-countdown"]',
    backButton: '[data-testid="email-otp-back-button"]',
    backToEmailButton: '[data-testid="email-otp-back-to-email-button"]',
    agreeAndContinueButton: '[data-testid="email-otp-agree-and-continue-button"]',
    agreementBackButton: '[data-testid="email-otp-agreement-back-button"]',
    errorMessage: '[data-testid="email-otp-error-message"]',
    // 409 email_not_registered guidance (auto-register off)
    notRegisteredMessage: '[data-testid="email-otp-not-registered-message"]',
    registerLink: '[data-testid="email-otp-register-link"]',
    backAfterConflictButton: '[data-testid="email-otp-back-after-conflict-button"]',

    // Not a standalone tab: config switches + save render in the `email` tab's
    // email-otp-section; navigation goes through email-tab
    tab: '[data-testid="email-otp-section"]',
    enabledSwitch: '[data-testid="email-otp-enabled-switch"]',
    autoRegisterSwitch: '[data-testid="email-otp-auto-register-switch"]',
    saveButton: '[data-testid="email-otp-save-button"]',
  },

  // US-LD-001/002 (login + JIT), US-LD-003 (admin config). The form card root has NO
  // ldap-config-form testid — treat ldap-url-input visibility as the form-ready signal
  ldap: {
    loginRouteToggle: '[data-testid="ldap-toggle"]',
    form: '[data-testid="ldap-login-form"]',
    usernameInput: '[data-testid="ldap-username-input"]',
    passwordInput: '[data-testid="ldap-password-input"]',
    submitButton: '[data-testid="ldap-submit-button"]',
    backButton: '[data-testid="ldap-back-button"]',

    settingsTab: '[data-testid="ldap-tab"]',
    enabledSwitch: '[data-testid="ldap-enabled-switch"]',
    urlInput: '[data-testid="ldap-url-input"]',
    starttlsSwitch: '[data-testid="ldap-starttls-switch"]',
    baseDnInput: '[data-testid="ldap-basedn-input"]',
    bindDnInput: '[data-testid="ldap-binddn-input"]',
    bindPasswordInput: '[data-testid="ldap-bind-password-input"]',
    userFilterInput: '[data-testid="ldap-user-filter-input"]',
    mailAttributeInput: '[data-testid="ldap-mail-attribute-input"]',
    saveButton: '[data-testid="ldap-save-button"]',
    // Encryption-channel cross-field violation (ldap:// without StartTLS, ldaps:// with
    // StartTLS) attaches to the starttls field
    starttlsError: '[data-testid="ldap-starttls-error"]',
    // Blocked-save gate: enabling with a service-account DN but neither a stored nor a
    // newly-typed password
    bindPasswordError: '[data-testid="ldap-bind-password-error"]',
  },

  // US-IAP-001 (provider config), US-IAP-002 (create mapping). Google form ships canonical
  // testids (google-package-name-input / google-service-account-json-input) — use them
  // directly; no label-based fallback required.
  iap: {
    paymentProvidersPage: '[data-testid="payment-providers-page"]',
    providerList: '[data-testid="provider-list"]',
    appleProviderRow: '[data-testid="apple-provider-row"]',
    googleProviderRow: '[data-testid="google-provider-row"]',
    wechatProviderRow: '[data-testid="wechat-provider-row"]',
    editAppleButton: '[data-testid="edit-apple-button"]',
    editGoogleButton: '[data-testid="edit-google-button"]',
    editWechatButton: '[data-testid="edit-wechat-button"]',
    deleteAppleButton: '[data-testid="delete-apple-button"]',
    deleteGoogleButton: '[data-testid="delete-google-button"]',
    // `add-${type}-button` is rendered per unconfigured provider type
    addButton: (type: 'apple' | 'google') => `[data-testid="add-${type}-button"]`,

    // When the provider protects active subscriptions, delete-confirm-button is NOT
    // rendered (active-sub count + Cancel-only footer); delete tests assume an empty set
    deleteConfirmDialog: '[data-testid="delete-confirm-dialog"]',
    deleteConfirmButton: '[data-testid="delete-confirm-button"]',
    deleteCancelButton: '[data-testid="delete-cancel-button"]',

    appleConfigPage: '[data-testid="apple-config-form-page"]',
    appleConfigHeading: '[data-testid="apple-config-form-page-heading"]',
    appleConfigForm: '[data-testid="apple-config-page-form"]',
    appleBundleIdInput: '[data-testid="apple-bundle-id-input"]',
    appleIssuerIdInput: '[data-testid="apple-issuer-id-input"]',
    appleKeyIdInput: '[data-testid="apple-key-id-input"]',
    applePrivateKeyP8Input: '[data-testid="apple-private-key-p8-input"]',
    appleEnvironmentSelect: '[data-testid="apple-environment-select"]',
    appleEnvironmentSelectTrigger: '[data-testid="apple-environment-select-trigger"]',
    appleConfigSubmitButton: '[data-testid="apple-config-page-submit-button"]',
    appleConfigCancelButton: '[data-testid="apple-config-page-cancel-button"]',

    googleConfigPage: '[data-testid="google-config-form-page"]',
    googleConfigHeading: '[data-testid="google-config-form-page-heading"]',
    googleConfigForm: '[data-testid="google-config-page-form"]',
    googlePackageNameInput: '[data-testid="google-package-name-input"]',
    googleServiceAccountJsonInput: '[data-testid="google-service-account-json-input"]',
    googleConfigSubmitButton: '[data-testid="google-config-page-submit-button"]',
    googleConfigCancelButton: '[data-testid="google-config-page-cancel-button"]',

    createMappingPage: '[data-testid="create-entitlement-mapping-page"]',
    createMappingButton: '[data-testid="create-mapping-button"]',
    createMappingProviderSelect: '[data-testid="create-mapping-provider-select"]',
    createMappingBillingTypeSelect: '[data-testid="create-mapping-billing-type-select"]',
    createMappingBillingPeriodSelect: '[data-testid="create-mapping-billing-period-select"]',
    createMappingExternalProductIdInput:
      '[data-testid="create-mapping-external-product-id-input"]',
    createMappingExternalPriceIdInput: '[data-testid="create-mapping-external-price-id-input"]',
    createMappingEntitlementKeyInput: '[data-testid="create-mapping-entitlement-key-input"]',
    createMappingGrantedRoles: '[data-testid="create-mapping-granted-roles"]',
    createMappingSubmitError: '[data-testid="create-mapping-submit-error"]',
    createMappingSubmitButton: '[data-testid="create-mapping-submit-button"]',
    createMappingCancelButton: '[data-testid="create-mapping-cancel-button"]',
  },

  // US-PL-001 (bind/rebind/unbind), US-PL-002 (SMS-OTP login), US-PL-004 (admin channel)
  phoneOtp: {
    loginRouteToggle: '[data-testid="phone-otp-toggle"]',
    form: '[data-testid="phone-otp-login-form"]',
    phoneInput: '[data-testid="phone-otp-phone-input"]',
    sendButton: '[data-testid="phone-otp-send-btn"]',
    codeInput: '[data-testid="phone-otp-code-input"]',
    codeDigit: (index: number) => `[data-testid="phone-otp-code-digit-${index}"]`,
    verifyButton: '[data-testid="phone-otp-verify-btn"]',
    resendButton: '[data-testid="phone-otp-resend-btn"]',
    resendCountdown: '[data-testid="phone-otp-resend-countdown"]',
    backButton: '[data-testid="phone-otp-back-button"]',
    backToPhoneButton: '[data-testid="phone-otp-back-to-phone-button"]',
    errorMessage: '[data-testid="phone-otp-error-message"]',
    // Uniform anti-enumeration surface: shown for every send outcome —
    // registered and unregistered numbers render identically.
    neutralHint: '[data-testid="phone-otp-neutral-hint"]',

    securityTab: '[data-testid="phone-security-tab"]',
    statusCard: '[data-testid="phone-status-card"]',
    boundValue: '[data-testid="phone-bound-value"]',
    verifiedBadge: '[data-testid="phone-verified-badge"]',
    bindButton: '[data-testid="phone-bind-button"]',
    unbindButton: '[data-testid="phone-unbind-button"]',
    bindDialog: '[data-testid="phone-bind-dialog"]',
    bindPasswordInput: '[data-testid="phone-bind-password-input"]',
    bindVerifyFactorButton: '[data-testid="phone-bind-verify-button"]',
    bindPhoneInput: '[data-testid="phone-bind-phone-input"]',
    bindSendButton: '[data-testid="phone-bind-send-btn"]',
    bindCodeStep: '[data-testid="phone-bind-code-step"]',
    bindCodeDigit: (index: number) => `[data-testid="phone-bind-code-digit-${index}"]`,
    bindConfirmButton: '[data-testid="phone-bind-confirm-btn"]',
    bindDonePanel: '[data-testid="phone-bind-done-panel"]',
    bindDoneButton: '[data-testid="phone-bind-done-button"]',
    bindDialogError: '[data-testid="phone-bind-error-message"]',
    unbindDialog: '[data-testid="phone-unbind-dialog"]',
    confirmUnbindButton: '[data-testid="confirm-unbind-phone-button"]',
    unbindPasswordInput: '[data-testid="phone-unbind-password-input"]',
    unbindVerifyFactorButton: '[data-testid="phone-unbind-verify-button"]',
    unbindDonePanel: '[data-testid="phone-unbind-done-panel"]',
    unbindDoneButton: '[data-testid="phone-unbind-done-button"]',

    smsTab: '[data-testid="sms-tab"]',
    smsConfigForm: '[data-testid="sms-config-form"]',
    smsProviderRadio: '[data-testid="sms-provider-radio"]',
    // RadioGroupItem has no per-value testid; anchored on its DOM id
    smsProviderAliyun: '#sms-provider-aliyun',
    smsAliyunAccessKeyIdInput: '[data-testid="sms-aliyun-access-key-id-input"]',
    smsAliyunAccessKeySecretInput: '[data-testid="sms-aliyun-access-key-secret-input"]',
    smsAliyunSignNameInput: '[data-testid="sms-aliyun-sign-name-input"]',
    smsAliyunTemplateCodeInput: '[data-testid="sms-aliyun-template-code-input"]',
    smsSaveButton: '[data-testid="sms-save-button"]',
    smsStatusBadge: '[data-testid="sms-config-status-badge"]',
    smsMissingFields: '[data-testid="sms-missing-fields"]',
    smsTestPhoneInput: '[data-testid="sms-test-phone-input"]',
    smsTestSendButton: '[data-testid="sms-test-send-button"]',
    smsTestSuccess: '[data-testid="sms-test-success"]',
    smsTestError: '[data-testid="sms-test-error"]',
    smsTestLocaleInput: '[data-testid="sms-test-locale-input"]',
    smsTestDispatchMeta: '[data-testid="sms-test-dispatch-meta"]',
    smsAllowedRegions: '[data-testid="sms-config-allowed-regions"]',
    phoneLoginSwitch: '[data-testid="phone-login-enabled-switch"]',
    phoneLoginSwitchTooltip: '[data-testid="phone-login-enabled-switch-tooltip"]',
    phoneLoginSwitchTooltipTrigger: '[data-testid="phone-login-enabled-switch-tooltip-trigger"]',
    defaultCountryCodeInput: '[data-testid="default-country-code-input"]',
    phoneLoginSaveButton: '[data-testid="phone-login-save-button"]',
  },

  // US-SP-005/US-SP-006 multi-channel region routing (sms-routing-panel.tsx).
  // Channel/route inputs are parameterized by their dynamic row index.
  smsRouting: {
    panel: '[data-testid="sms-routing-panel"]',
    modeBadge: '[data-testid="sms-routing-mode-badge"]',
    whitelistNotice: '[data-testid="sms-routing-whitelist-notice"]',
    channelsSection: '[data-testid="sms-routing-channels-section"]',
    addChannelButton: '[data-testid="sms-routing-add-channel-button"]',
    channel: (index: number) => `[data-testid="sms-routing-channel-${index}"]`,
    channelIdInput: (index: number) => `[data-testid="sms-routing-channel-${index}-id-input"]`,
    channelNameInput: (index: number) => `[data-testid="sms-routing-channel-${index}-name-input"]`,
    channelProviderSelect: (index: number) => `[data-testid="sms-routing-channel-${index}-provider-select"]`,
    channelAliyunAccessKeyIdInput: (index: number) =>
      `[data-testid="sms-routing-channel-${index}-aliyun-access-key-id-input"]`,
    channelAliyunSignNameInput: (index: number) =>
      `[data-testid="sms-routing-channel-${index}-aliyun-sign-name-input"]`,
    channelTwilioAccountSidInput: (index: number) =>
      `[data-testid="sms-routing-channel-${index}-twilio-account-sid-input"]`,
    channelTwilioFromInput: (index: number) =>
      `[data-testid="sms-routing-channel-${index}-twilio-from-input"]`,
    channelSecretInput: (index: number) => `[data-testid="sms-routing-channel-${index}-secret-input"]`,
    channelHasSecretBadge: (index: number) => `[data-testid="sms-routing-channel-${index}-has-secret-badge"]`,
    channelDefaultLocaleInput: (index: number) =>
      `[data-testid="sms-routing-channel-${index}-default-locale-input"]`,
    channelDefaultTemplateInput: (index: number) =>
      `[data-testid="sms-routing-channel-${index}-default-template-input"]`,
    channelAddTemplateButton: (index: number) =>
      `[data-testid="sms-routing-channel-${index}-add-template-button"]`,
    channelTemplateLocaleInput: (index: number, templateIndex: number) =>
      `[data-testid="sms-routing-channel-${index}-template-${templateIndex}-locale-input"]`,
    channelTemplateIdInput: (index: number, templateIndex: number) =>
      `[data-testid="sms-routing-channel-${index}-template-${templateIndex}-id-input"]`,
    routesSection: '[data-testid="sms-routing-routes-section"]',
    addRouteButton: '[data-testid="sms-routing-add-route-button"]',
    route: (index: number) => `[data-testid="sms-routing-route-${index}"]`,
    routeNameInput: (index: number) => `[data-testid="sms-routing-route-${index}-name-input"]`,
    routeChannelSelect: (index: number) => `[data-testid="sms-routing-route-${index}-channel-select"]`,
    routeRegionsInput: (index: number) => `[data-testid="sms-routing-route-${index}-regions-input"]`,
    overlapError: '[data-testid="sms-routing-overlap-error"]',
    saveButton: '[data-testid="sms-routing-save-button"]',
    saveError: '[data-testid="sms-routing-save-error"]',
    clearButton: '[data-testid="sms-routing-clear-button"]',
    clearDialog: '[data-testid="sms-routing-clear-dialog"]',
    clearConfirmButton: '[data-testid="sms-routing-clear-confirm-button"]',
    clearCancelButton: '[data-testid="sms-routing-clear-cancel-button"]',
  },

  // US-SP-008 cross-app SSO re-auth (sso-reauth-panel.tsx + reauth-factor-form.tsx
  // testIdPrefix="sso-reauth"). The panel is inlined on /auth/consent; the dialog
  // wraps the same panel for the first-party switch-client interception.
  ssoReauth: {
    panel: '[data-testid="sso-reauth-panel"]',
    dialog: '[data-testid="sso-reauth-dialog"]',
    factorRadio: (factor: string) => `[data-testid="sso-reauth-factor-${factor}-radio"]`,
    passwordInput: '[data-testid="sso-reauth-password-input"]',
    verifyButton: '[data-testid="sso-reauth-verify-button"]',
    cancelButton: '[data-testid="sso-reauth-cancel-button"]',
    errorMessage: '[data-testid="sso-reauth-error-message"]',
  },

  // OAuth consent page (consent.tsx) — the authorize button testid comes from
  // the shared device authorize-confirm component.
  oauthConsent: {
    card: '[data-testid="oauth-consent-card"]',
    authorizeButton: '[data-testid="device-authorize-button"]',
  },

  // US-UA-001 (definition CRUD), US-UA-002 (admin maintenance), US-UA-005 (self-service).
  // LOUD NOTE: the `attribute-value-type-select` testid sits on the Radix Select ROOT (no
  // DOM node) — the SelectTrigger carries the DOM id `attribute-value-type`; locate the
  // trigger by that id inside the definition dialog. Value-editor selects carry testids on
  // the trigger button directly.
  userAttributes: {
    settingsTab: '[data-testid="user-attributes-tab"]',
    panel: '[data-testid="user-attributes-panel"]',
    createButton: '[data-testid="create-attribute-button"]',
    row: (name: string) => `[data-testid="attribute-row-${name}"]`,
    rowEditButton: (name: string) => `[data-testid="attribute-row-${name}-edit-button"]`,
    rowDeleteButton: (name: string) => `[data-testid="attribute-row-${name}-delete-button"]`,

    definitionDialog: '[data-testid="attribute-definition-dialog"]',
    nameInput: '[data-testid="attribute-name-input"]',
    displayNameInput: '[data-testid="attribute-display-name-input"]',
    // Radix trigger DOM id — NOT a testid
    valueTypeSelectTrigger: '#attribute-value-type',
    maxLengthInput: '[data-testid="attribute-max-length-input"]',
    regexInput: '[data-testid="attribute-regex-input"]',
    enumOptionsInput: '[data-testid="attribute-enum-options-input"]',
    requiredSwitch: '[data-testid="attribute-required-switch"]',
    multiValueSwitch: '[data-testid="attribute-multi-value-switch"]',
    selfEditableSwitch: '[data-testid="attribute-self-editable-switch"]',
    thirdPartyVisibleSwitch: '[data-testid="attribute-third-party-visible-switch"]',
    definitionError: '[data-testid="attribute-definition-error"]',
    conflictCount: '[data-testid="attribute-conflict-count"]',
    conflictSamples: '[data-testid="attribute-conflict-samples"]',
    definitionSubmitButton: '[data-testid="attribute-definition-submit-button"]',
    definitionCancelButton: '[data-testid="attribute-definition-cancel-button"]',
    deleteDialog: '[data-testid="delete-attribute-dialog"]',
    confirmDeleteButton: '[data-testid="confirm-delete-attribute-button"]',

    // Edit-user dialog section (prefix `user-attribute-`)
    section: '[data-testid="user-attributes-section"]',
    attributeField: (prefix: string, name: string, kind: 'input' | 'select' | 'error') =>
      `[data-testid="${prefix}${name}-${kind}"]`,
    attributeValueRow: (prefix: string, name: string, index: number) =>
      `[data-testid="${prefix}${name}-value-${index}"]`,
    attributeAddRow: (prefix: string, name: string) =>
      `[data-testid="${prefix}${name}-add-row"]`,

    // Profile self-service form (prefix `my-attribute-`)
    selfServiceSection: '[data-testid="self-service-attributes-section"]',
    selfServiceSaveButton: '[data-testid="self-service-attributes-save-button"]',
  },
};

// Selector helper for multiple fallback selectors
export function getSelector(selector: string | string[]): string {
  if (Array.isArray(selector)) {
    return selector.join(", ");
  }
  return selector;
}
