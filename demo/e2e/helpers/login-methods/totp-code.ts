// RFC 6238 TOTP generation (HMAC-SHA256, backend compatible) for E2E demos.

import crypto from 'crypto'

export function generateTOTPCodeFromSecret(secret: string): string {
  const decodedSecret = base32Decode(secret)

  const timeStep = Math.floor(Date.now() / 1000 / 30)

  const hmac = crypto.createHmac('sha256', decodedSecret)
  const buffer = Buffer.alloc(8)
  buffer.writeBigUInt64BE(BigInt(timeStep))
  hmac.update(buffer)
  const hash = hmac.digest()

  const offset = hash[hash.length - 1] & 0x0f
  const truncatedHash = hash.slice(offset, offset + 4)

  const code = truncatedHash.readUInt32BE(0) & 0x7fffffff
  const totpCode = (code % 1000000).toString().padStart(6, '0')

  return totpCode
}

export function generateTOTPCodeForDate(secret: string, date: Date): string {
  const decodedSecret = base32Decode(secret)
  const timeStep = Math.floor(date.getTime() / 1000 / 30)

  const hmac = crypto.createHmac('sha256', decodedSecret)
  const buffer = Buffer.alloc(8)
  buffer.writeBigUInt64BE(BigInt(timeStep))
  hmac.update(buffer)
  const hash = hmac.digest()

  const offset = hash[hash.length - 1] & 0x0f
  const truncatedHash = hash.slice(offset, offset + 4)

  const code = truncatedHash.readUInt32BE(0) & 0x7fffffff
  const totpCode = (code % 1000000).toString().padStart(6, '0')

  return totpCode
}

export function generateTOTPCodeSequence(
  secret: string,
  count: number = 3,
  stepSeconds: number = 30
): string[] {
  const codes: string[] = []
  const decodedSecret = base32Decode(secret)
  const currentTime = Math.floor(Date.now() / 1000)

  for (let i = 0; i < count; i++) {
    const timeStep = Math.floor((currentTime + i * stepSeconds) / 30)

    const hmac = crypto.createHmac('sha256', decodedSecret)
    const buffer = Buffer.alloc(8)
    buffer.writeBigUInt64BE(BigInt(timeStep))
    hmac.update(buffer)
    const hash = hmac.digest()

    const offset = hash[hash.length - 1] & 0x0f
    const truncatedHash = hash.slice(offset, offset + 4)

    const code = truncatedHash.readUInt32BE(0) & 0x7fffffff
    const totpCode = (code % 1000000).toString().padStart(6, '0')

    codes.push(totpCode)
  }

  return codes
}

function base32Decode(str: string): Buffer {
  // Base32 alphabet (RFC 4648)
  const alphabet = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567'

  // Remove whitespace and padding
  str = str.toUpperCase().replace(/[^A-Z2-7]/g, '')

  const bits: number[] = []
  for (const char of str) {
    const val = alphabet.indexOf(char)
    if (val === -1) continue

    // Each base32 character represents 5 bits
    bits.push((val >> 4) & 0x0f, (val >> 3) & 0x01, (val >> 2) & 0x01, (val >> 1) & 0x01, val & 0x01)
  }

  const bytes: number[] = []
  for (let i = 0; i + 8 <= bits.length; i += 8) {
    let byte = 0
    for (let j = 0; j < 8; j++) {
      byte = (byte << 1) | (bits[i + j] || 0)
    }
    bytes.push(byte)
  }

  return Buffer.from(bytes)
}

export function isValidTOTPCode(code: string): boolean {
  return /^\d{6}$/.test(code)
}

export const TEST_SECRETS = {
  default: 'JBSWY3DPEHPK3PXP',

  alternative: 'KRSXGZDFNQW4L33A',
  backup: 'M5WGY3DPEHPK3PXP',
}

export function generateTestBackupCodes(): string[] {
  const codes: string[] = []
  for (let i = 0; i < 10; i++) {
    const code = (Math.floor(Math.random() * 1000000)).toString().padStart(6, '0')
    codes.push(code)
  }
  return codes
}
