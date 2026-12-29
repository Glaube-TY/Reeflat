import {OperationError} from '@reeflat/contracts';

export function frameOffset(value: unknown): number {
 const offset = typeof value === 'string' && /^(0|[1-9]\d*)$/.test(value) ? Number(value) : value;
 if (typeof offset !== 'number' || !Number.isSafeInteger(offset) || offset < 0) throw new OperationError('invalid_argument');
 return offset;
}

function width(point: number) {
 return point < 128 ? 1 : point < 2048 ? 2 : point < 65536 ? 3 : 4;
}

export function textBytes(text: string) {
 if (/[\uD800-\uDFFF]/u.test(text) || text.includes('\0')) throw new OperationError('invalid_argument');
 let bytes = 0;
 for (let i = 0; i < text.length;) {
  const point = text.codePointAt(i)!;
  bytes += width(point);
  i += point > 65535 ? 2 : 1;
 }
 return bytes;
}

export function* textFrames(text: string, startBytes = 0, maxBytes = 8192) {
 if (maxBytes < 4 || maxBytes > 8192 || !Number.isInteger(maxBytes)) throw new OperationError('invalid_argument');
 let start = 0, offset = 0, end = 0, escaped = 0;
 for (let i = 0; i < text.length;) {
  const point = text.codePointAt(i)!;
  const bytes = width(point);
  const wire = point < 32 || point === 60 || point === 62 || point === 38 || point === 8232 || point === 8233 ? 6 : point === 34 || point === 92 ? 2 : bytes;
  if (!point || point >= 0xd800 && point <= 0xdfff) throw new OperationError('invalid_argument');
  if (end < startBytes) {
   if (end + bytes > startBytes) throw new OperationError('conflict');
   offset = end += bytes;
   start = i += point > 65535 ? 2 : 1;
   continue;
  }
  if (end + bytes - offset > maxBytes || escaped + wire > 13000) {
   yield {offset, text: text.slice(start, i), end};
   start = i;
   offset = end;
   escaped = 0;
  }
  end += bytes;
  escaped += wire;
  i += point > 65535 ? 2 : 1;
 }
 if (end < startBytes) throw new OperationError('conflict');
 if (end > offset) yield {offset, text: text.slice(start), end};
}
