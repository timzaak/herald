export function toDateInputValue(value?: string): string {
  if (!value) {
    return ''
  }
  return value.includes('T') ? value.split('T')[0] : value
}

export function toUtcDateRangeBoundary(value: string, boundary: 'start' | 'end'): string {
  const suffix = boundary === 'start' ? 'T00:00:00.000Z' : 'T23:59:59.999Z'
  return new Date(`${value}${suffix}`).toISOString()
}

export function formatDate(dateString: string | null | undefined): string {
  if (!dateString) return '-'
  return new Date(dateString).toLocaleDateString('en-US', {
    year: 'numeric',
    month: 'short',
    day: 'numeric',
  })
}

/**
 * Fixed-width date-time with explicit local UTC offset so the instant is
 * unambiguous across viewers and reconcilable with the backend's UTC storage.
 * Built from date parts — deterministic across locales.
 */
export function formatDateTimeShort(dateString: string): string {
  const d = new Date(dateString)
  const pad = (n: number) => String(n).padStart(2, '0')
  // getTimezoneOffset is in minutes, positive when local is BEHIND UTC (sign inverted).
  const off = d.getTimezoneOffset()
  const sign = off <= 0 ? '+' : '-'
  const abs = Math.abs(off)
  const h = Math.floor(abs / 60)
  const mm = abs % 60
  const offset = mm === 0 ? `UTC${sign}${h}` : `UTC${sign}${h}:${pad(mm)}`
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())} ${offset}`
}
