export const attachmentLimit = 8;
export const selectionLimit = 10;
export const reviewBudget = 5200;

export function utf8Bytes(value: string) {
  let bytes = 0;
  for (const character of value) {
    const point = character.codePointAt(0)!;
    bytes += point < 0x80 ? 1 : point < 0x800 ? 2 : point < 0x10000 ? 3 : 4;
  }
  return bytes;
}

export function fitsBody(value: string, budget = 6500) {
  return !/[\uD800-\uDFFF]/u.test(value) && !value.includes('\0') && value.length <= 4096 &&
    utf8Bytes(JSON.stringify(value)) <= budget;
}

export function isSourceUrl(value: string) {
  return value.length <= 1024 && /^https?:\/\/[^/\s<>"@]+(?:[/?#][^\s<>"]*)?$/i.test(value);
}
