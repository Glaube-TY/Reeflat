import { isAlias, isMap, isScalar, isSeq, parseDocument, type Node } from 'yaml';
import { isReeflatId } from '../../../packages/contracts/src/index.ts';
import {isDocumentIcon} from '../../../sdk/plugin/document-icon.js';

const system = ['id', 'title', 'tags', 'created', 'updated'];
type Value = null | boolean | number | bigint | string | Value[] | { [key: string]: Value };
export interface Note {
  readonly source: string;
  readonly raw: string;
  readonly body: string;
  readonly start: number;
  readonly bodyStart: number;
  readonly fields: Readonly<Record<string, Value>>;
  readonly ranges: Readonly<Record<string, readonly [number, number]>>;
}
function invalid(): never { throw new Error('Invalid Markdown frontmatter'); }
function wellFormed(text: string) {
  for (let i = 0; i < text.length; i++) {
    const c = text.charCodeAt(i);
    if (c >= 0xd800 && c <= 0xdbff) {
      const next = text.charCodeAt(++i);
      if (!(next >= 0xdc00 && next <= 0xdfff)) invalid();
    } else if (c >= 0xdc00 && c <= 0xdfff) invalid();
  }
}
export function timestamp(value: Value | undefined): bigint {
  if (typeof value !== 'string') invalid();
  const match = /^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2}):(\d{2})(?:\.(\d{1,6}))?(Z|[+-]\d{2}:\d{2})$/.exec(value);
  if (!match) invalid();
  const [year, month, day, hour, minute, second] = match.slice(1, 7).map(Number);
  const zone = match[8], zh = zone === 'Z' ? 0 : Number(zone.slice(1, 3)), zm = zone === 'Z' ? 0 : Number(zone.slice(4));
  if (year < 1 || month < 1 || month > 12 || day < 1 || hour > 23 || minute > 59 || second > 59 ||
      zh > 23 || zm > 59 || zone === '-00:00') invalid();
  const date = new Date(0);
  date.setUTCFullYear(year, month - 1, day);
  date.setUTCHours(hour, minute, second, 0);
  if (date.getUTCFullYear() !== year || date.getUTCMonth() !== month - 1 || date.getUTCDate() !== day) invalid();
  const offset = (zh * 60 + zm) * 60000 * (zone.startsWith('-') ? -1 : 1);
  return BigInt(date.getTime() - offset) * 1000n + BigInt((match[7] ?? '').padEnd(6, '0'));
}
export function formatTimestamp(value: string) {
  const micros = timestamp(value);
  let seconds = micros / 1000000n, fraction = micros % 1000000n;
  if (fraction < 0) { seconds--; fraction += 1000000n; }
  const digits = fraction.toString().padStart(6, '0');
  return new Date(Number(seconds) * 1000).toISOString().slice(0, -5) + '.' +
    (digits.endsWith('000') ? digits.slice(0, 3) : digits) + 'Z';
}
let previousHeader: Readonly<{raw: string; document: ReturnType<typeof parseDocument>}> | undefined;

export function parseNote(source: string, expectedId?:string): Note {
  if (source.length > 8 * 1024 * 1024) invalid();
  wellFormed(source);
  const opening = /^(?:\uFEFF)?---\r?\n/.exec(source);
  if (!opening) invalid();
  const start = opening[0].length;
  const closing = /^---\r?(?:\n|$)/gm;
  closing.lastIndex = start;
  const end = closing.exec(source);
  if (!end || end.index - start > 64 * 1024) invalid();
  const raw = source.slice(start, end.index);
  const document =
    previousHeader?.raw === raw ? previousHeader.document :
    parseDocument(raw, { schema: 'core', uniqueKeys: true, strict: true, prettyErrors: false, intAsBigInt: true });
  if (document.errors.length || !isMap(document.contents) || document.directives?.yaml.explicit ||
      Object.keys(document.directives?.tags ?? {}).some(key => key !== '!!')) invalid();
  let nodes = 0, textUnits = 0;
  function value(node: Node | null | undefined, depth: number): Value {
    if (++nodes > 4096 || depth > 32) invalid();
    if (!node) return null;
    if (isAlias(node) || node.tag || 'anchor' in node && node.anchor) invalid();
    if (isScalar(node)) {
      const result = node.value as unknown;
      if (typeof result === 'bigint') {
        return result >= BigInt(Number.MIN_SAFE_INTEGER) && result <= BigInt(Number.MAX_SAFE_INTEGER) ? Number(result) : result;
      }
      if (typeof result === 'string') { textUnits += result.length; if (textUnits > 64 * 1024) invalid(); return result; }
      if (result === null || typeof result === 'boolean' || typeof result === 'number' && Number.isFinite(result)) return result;
      invalid();
    }
    if (isSeq(node)) return Object.freeze(node.items.map(item => value(item as Node, depth + 1))) as unknown as Value[];
    if (isMap(node)) {
      const entries: [string, Value][] = [];
      for (const pair of node.items) {
        const key = value(pair.key as Node, depth + 1);
        if (typeof key !== 'string' || key === '<<') invalid();
        entries.push([key, value(pair.value as Node, depth + 1)]);
      }
      entries.sort(([a], [b]) => a < b ? -1 : a > b ? 1 : 0);
      return Object.freeze(Object.fromEntries(entries));
    }
    invalid();
  }
  const fields = value(document.contents, 1) as Record<string, Value>;
  if (typeof fields.id !== 'string' || !isReeflatId(fields.id) || expectedId!==undefined&&fields.id!==expectedId || typeof fields.title !== 'string' ||
      !Array.isArray(fields.tags) || fields.tags.some(tag => typeof tag !== 'string') ||
      fields.parentId != null && (typeof fields.parentId !== 'string' || !isReeflatId(fields.parentId) || fields.parentId === fields.id) ||
      Object.hasOwn(fields,'icon') && !isDocumentIcon(fields.icon) ||
      timestamp(fields.updated) < timestamp(fields.created)) invalid();
  const ranges: Record<string, readonly [number, number]> = Object.create(null);
  for (const pair of document.contents.items) {
    const key = (pair.key as { value: string }).value;
    const range = (pair.value as Node | null)?.range;
    if (range) ranges[key] = [start + range[0], start + range[1]];
  }
  previousHeader = raw.length <= 4096 ? Object.freeze({raw, document}) : undefined;
  const bodyStart = closing.lastIndex;
  return Object.freeze({ source, raw, body: source.slice(bodyStart), start, bodyStart, fields,
    ranges: Object.freeze(ranges) });
}

export function createNote(id: string, title: string, now: string, body = '', tags: readonly string[] = [], parentId?: string | null): Note {
  const fields: Record<string, Value> = { id, title, tags: [...tags], created: formatTimestamp(now), updated: formatTimestamp(now), ...(parentId === undefined ? {} : {parentId}) };
  return parseNote('---\n' + [...system, ...(parentId === undefined ? [] : ['parentId'])].map(key => JSON.stringify(key) + ': ' + JSON.stringify(fields[key]) + '\n').join('') +
    '---\n' + body);
}

export function parseNotePrefix(prefix: string, complete: boolean): Note | null {
  const available = complete ? prefix : prefix.slice(0, prefix.lastIndexOf('\n') + 1);
  const opening = /^(?:\uFEFF)?---\r?\n/.exec(available);
  if (!opening) invalid();
  const closing = /^---\r?(?:\n|$)/gm; closing.lastIndex = opening[0].length;
  if (!closing.exec(available)) {
    if (!complete && prefix.length <= 64 * 1024 + 8192) return null;
    invalid();
  }
  return parseNote(available);
}

export function utf8Length(text: string): number {
  let bytes = 0;
  for (const char of text) {
    const point = char.codePointAt(0)!;
    if (point >= 0xd800 && point <= 0xdfff) invalid();
    bytes += point < 0x80 ? 1 : point < 0x800 ? 2 : point < 0x10000 ? 3 : 4;
  }
  return bytes;
}
function utf16Offset(source: string, offset: number): number {
  if (!Number.isSafeInteger(offset) || offset < 0) invalid();
  let bytes = 0, units = 0;
  for (const char of source) {
    if (bytes === offset) return units;
    bytes += utf8Length(char); units += char.length;
    if (bytes > offset) invalid();
  }
  if (bytes !== offset) invalid();
  return units;
}

export interface Edit { start: number; end: number; text: string }
function equal(a: Value | undefined, b: Value | undefined): boolean {
  if (Object.is(a, b)) return true;
  if (Array.isArray(a) && Array.isArray(b)) return a.length === b.length && a.every((item, index) => equal(item, b[index]));
  if (a && b && typeof a === 'object' && typeof b === 'object' && !Array.isArray(a) && !Array.isArray(b)) {
    const keys = Object.keys(a), other = Object.keys(b);
    return keys.length === other.length && keys.every((key, index) => key === other[index] && equal(a[key], b[key]));
  }
  return false;
}
export function metadataEdits(note: Note, changes: Record<string, Value>, updated: string): Edit[] {
  for (const key of Object.keys(changes)) if (!['title', 'tags', 'parentId', 'icon'].includes(key)) invalid();
  if (timestamp(updated) < timestamp(note.fields.updated)) updated = String(note.fields.updated);
  const target = { ...changes, updated: formatTimestamp(updated) };
  const edits: Edit[] = [];
  const newline = note.source.slice(0, note.start).endsWith('\r\n') ? '\r\n' : '\n';
  for (const [key, field] of Object.entries(target)) {
    const range = note.ranges[key];
    const previous = range ? note.source.slice(range[0], range[1]) : '';
    const trailing = /(?:\r\n|\r|\n)$/.exec(previous)?.[0] ?? '';
    const at = note.start + note.raw.length;
    edits.push({ start: range?.[0] ?? at, end: range?.[1] ?? at,
      text: range ? JSON.stringify(field) + trailing : JSON.stringify(key) + ': ' + JSON.stringify(field) + newline });
  }
  edits.sort((a, b) => a.start - b.start);
  let changed = note.source;
  for (const edit of [...edits].reverse()) changed = changed.slice(0, edit.start) + edit.text + changed.slice(edit.end);
  const after = parseNote(changed);
  if (after.fields.id !== note.fields.id || after.body !== note.body ||
      timestamp(after.fields.created) !== timestamp(note.fields.created)) invalid();
  for (const [key, before] of Object.entries(note.fields)) {
    if (!(key in target) && !equal(after.fields[key], before)) invalid();
  }
  for (const [key, expected] of Object.entries(target)) if (!equal(after.fields[key], expected)) invalid();
  return edits.map(edit => ({ start: utf8Length(note.source.slice(0, edit.start)),
    end: utf8Length(note.source.slice(0, edit.end)), text: edit.text }));
}
export function applyEdits(source: string, edits: Edit[]) {
  let result = source;
  for (const edit of [...edits].reverse()) {
    const start = utf16Offset(result, edit.start), end = utf16Offset(result, edit.end);
    if (end < start) invalid();
    wellFormed(edit.text);
    result = result.slice(0, start) + edit.text + result.slice(end);
  }
  return result;
}
export function editNote(note: Note, changes: Record<string, Value>, body: string, updated: string): Note {
  const edited = parseNote(applyEdits(note.source, metadataEdits(note, changes, updated)));
  return parseNote(edited.source.slice(0, edited.bodyStart) + body);
}
