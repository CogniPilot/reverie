/** Simulate an independent authenticator for HTTP sign-in tests. */
import { createHmac } from 'node:crypto';

const alphabet = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567';

export function base32Decode(secret: string): Buffer {
  let bits = 0;
  let value = 0;
  const decoded: number[] = [];
  for (const symbol of secret) {
    const digit = alphabet.indexOf(symbol);
    if (digit < 0) throw Error('Invalid authenticator fixture secret');
    value = (value << 5) | digit;
    bits += 5;
    if (bits >= 8) {
      bits -= 8;
      decoded.push((value >>> bits) & 255);
    }
  }
  return Buffer.from(decoded);
}

export function hotp(secret: Buffer, counter: number): string {
  const input = Buffer.alloc(8);
  input.writeBigUInt64BE(BigInt(counter));
  const digest = createHmac('sha1', secret).update(input).digest();
  const code = digest.readUInt32BE(digest[19] & 15) & 0x7fff_ffff;
  return String(code % 1_000_000).padStart(6, '0');
}

export function totpStep(nowMs: number): number {
  return Math.floor(nowMs / 30_000);
}
