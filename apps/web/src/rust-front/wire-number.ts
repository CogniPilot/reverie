/** JSON transports IEEE-754 observations as their original eight bytes. */
export function scalar(value: number): number[] {
  const bytes = Buffer.allocUnsafe(8);
  bytes.writeDoubleLE(value);
  return Array.from(bytes);
}

export function numberFromWire(value: unknown): number {
  if (!Array.isArray(value) || value.length !== 8 || value.some((byte) => !Number.isInteger(byte) || byte < 0 || byte > 255))
    throw new Error('Invalid terminal number');
  return Buffer.from(value).readDoubleLE();
}
