export const TRANSACTION_TYPES = {
  RECHARGE: 'recharge',
  CONSUME: 'consume',
} as const

export type TransactionType = typeof TRANSACTION_TYPES[keyof typeof TRANSACTION_TYPES]

export const RENEWAL_PERIOD_TYPES = {
  MONTHLY: 'monthly',
  YEARLY: 'yearly',
} as const

export type RenewalPeriodType = typeof RENEWAL_PERIOD_TYPES[keyof typeof RENEWAL_PERIOD_TYPES]


export const WAIT_TIMES = {
  DEBOUNCE: 500,
  EXPORT: 1000,
  FILTER_APPLY: 500,
} as const

export const PLACEHOLDER_USER_ID = 'placeholder-user-id'
