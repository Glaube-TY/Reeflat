let lastTimestamp = -1;
let lastRandomA = 0;

export function newReeflatId(now = Date.now()): string {
  const timestamp = Math.max(0, Math.floor(now));
  const bytes = new Uint8Array(16);
  crypto.getRandomValues(bytes);

  const monotonic = timestamp === lastTimestamp;
  lastTimestamp = timestamp;
  const value = monotonic
    ? (lastRandomA + 1) & 0x0fff
    : ((bytes[6] << 8) | bytes[7]) & 0x0fff;
  lastRandomA = value;
  bytes[0] = (timestamp / 2 ** 40) & 0xff;
  bytes[1] = (timestamp / 2 ** 32) & 0xff;
  bytes[2] = (timestamp / 2 ** 24) & 0xff;
  bytes[3] = (timestamp / 2 ** 16) & 0xff;
  bytes[4] = (timestamp / 2 ** 8) & 0xff;
  bytes[5] = timestamp & 0xff;
  bytes[6] = 0x70 | ((value >> 8) & 0x0f);
  bytes[7] = value & 0xff;
  bytes[8] = (bytes[8] & 0x3f) | 0x80;
  return [...bytes]
    .map((byte) => byte.toString(16).padStart(2, '0'))
    .join('')
    .replace(/^(.{8})(.{4})(.{4})(.{4})(.{12})$/, '$1-$2-$3-$4-$5');
}

export function isReeflatId(value: string): boolean {
  return typeof value === 'string' && value.length === 36 && /^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(
    value,
  );
}
