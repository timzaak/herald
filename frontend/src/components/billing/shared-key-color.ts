// Color is decorative only: tests/Demo locate elements via the shared-key-chip testid, never via the hue.

/** FNV-1a 32-bit hash — small, dependency-free, stable across runs. */
function hashString(input: string): number {
  let hash = 0x811c9dc5
  for (let i = 0; i < input.length; i++) {
    hash ^= input.charCodeAt(i)
    hash = Math.imul(hash, 0x01000193)
  }
  return hash >>> 0
}

export interface SharedKeyColor {
  hue: number
  /** Layout/neutral classes only; the dynamic hue is applied via inline style (Tailwind can't bind dynamic hues). */
  className: string
}

/** Stable hue per key; empty keys collapse to neutral gray (no misleading "shared" color). */
export function deriveSharedKeyColor(key: string): SharedKeyColor {
  if (!key) {
    return { hue: 0, className: 'bg-muted-foreground' }
  }
  const hue = hashString(key) % 360
  return {
    hue,
    // Caller applies style={{ backgroundColor: `hsl(${hue} 70% 50%)` }}; className is layout only.
    className: '',
  }
}
