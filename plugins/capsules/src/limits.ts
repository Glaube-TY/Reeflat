export function utf8Bytes(value: string) {
  let bytes = 0;
  for (const character of value) {
    const point = character.codePointAt(0)!;
    bytes += point < 0x80 ? 1 : point < 0x800 ? 2 : point < 0x10000 ? 3 : 4;
  }
  return bytes;
}

export function fitsBody(value: string) {
  return typeof value === 'string' && !/[\uD800-\uDFFF]/u.test(value) && !value.includes('\0');
}

export function isSourceUrl(value: string) {
  return value.length <= 1024 && /^https?:\/\/[^/\s<>"@]+(?:[/?#][^\s<>"]*)?$/i.test(value);
}
