
/** Derive the E.164 storage/key form for a bare 11-digit CN mobile. */
export function toE164(bareCnPhone: string): string {
  const digits = bareCnPhone.replace(/\D/g, '')
  if (digits.length !== 11) {
    throw new Error(`[Phone Format] Expected a bare 11-digit CN mobile, got "${bareCnPhone}"`)
  }
  return `+86${digits}`
}
