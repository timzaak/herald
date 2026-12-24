import { type PaymentProviderInfo } from '@/lib/api-generated'
import { formatProviderName } from '@/components/billing/format-provider-name'

export function getEnabledProviders(providers?: PaymentProviderInfo[]): PaymentProviderInfo[] {
  return providers ?? []
}

export function formatProviderNames(providers: PaymentProviderInfo[]): string {
  return providers.map((p) => formatProviderName(p.platform)).join(', ')
}

export function getEnabledProviderNames(providers?: PaymentProviderInfo[]): string {
  return formatProviderNames(getEnabledProviders(providers))
}

export function maskSecret(value: string, show: boolean, visibleChars = 4): string {
  if (show || !value) return value
  const visible = value.substring(0, Math.min(visibleChars, value.length))
  const maskedLength = Math.max(20, value.length - visibleChars)
  return `${visible}${'*'.repeat(maskedLength)}`
}

export function maskConfiguredValue(value: string, show: boolean): string {
  if (show) return value
  return value ? '*********** (configured)' : 'Not configured'
}
