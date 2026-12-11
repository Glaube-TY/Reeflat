// Signed balances and transfer directions follow the SiYuan Homepage ledger.
export const currencyScale = { CNY: 2, USD: 2, HKD: 2, TWD: 2, JPY: 0, EUR: 2, GBP: 2, KRW: 0, SGD: 2, AUD: 2, CAD: 2 } as const;
export type Currency = keyof typeof currencyScale;
export type EntryKind = 'expense' | 'income' | 'transfer' | 'adjustment' | 'refund';
export type AccountKind = 'cash' | 'bank' | 'credit' | 'other';
export const accountKinds = ['cash', 'bank', 'credit', 'other'] as const;
export const entryKinds = ['expense', 'income', 'transfer', 'adjustment'] as const;
export const moneyLimit = 1_000_000_000_000;
export const idKey = (value: unknown): value is string => typeof value === 'string' &&
 /^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(value);
export const boundedMoney = (value: unknown): value is number => typeof value === 'number' && Number.isSafeInteger(value) && Math.abs(value) <= moneyLimit;
export const boundedText = (value: unknown, limit: number): value is string =>
 typeof value === 'string' && value.trim().length > 0 && value.length <= limit && !/[\u0000-\u001f\u007f]/.test(value);

export interface Version {
 revision: number;
 versionId: string;
}
export interface Account extends Version {
 accountId: string;
 name: string;
 kind: AccountKind;
 currency: Currency;
 openingMinor: number;
 postedMinor: number;
 archived: boolean;
 statement?: {day: string; amountMinor: number};
}
export interface Part {category: string; amountMinor: number}
export interface Entry extends Version {
 entryId: string;
 day: string;
 kind: EntryKind;
 amountMinor: number;
 currency: Currency;
 accountId: string;
 targetId: string | null;
 category: string | null;
 memo: string | null;
 tags?: string;
 parts?: Part[];
 refundOf?: string;
 occurrence?: {scheduleId: string; day: string};
}
export interface Budget extends Version {
 budgetId: string;
 month: string;
 currency: Currency;
 category: string | null;
 amountMinor: number;
}
export interface Schedule extends Version {
 scheduleId: string;
 name: string;
 day: string;
 frequency: 'weekly' | 'monthly' | 'yearly';
 active: boolean;
 kind: 'expense' | 'income' | 'transfer';
 amountMinor: number;
 accountId: string;
 targetId: string | null;
 category: string | null;
 currency: Currency;
}
export interface DueBill extends Schedule {
 nextDay: string | null;
 hasHistory: boolean;
}
export interface Page<T> {
 items: T[];
 nextCursor: string | null;
 totalCount: number;
 state: string;
}

export function currencyOf(value: unknown): Currency | undefined {
 const code = typeof value === 'string' ? value.trim().toUpperCase() : '';
 return Object.hasOwn(currencyScale, code) ? code as Currency : undefined;
}

export function toMinor(value: string | number, currency: Currency): number | null {
 const raw = String(value).trim().replace(',', '.');
 const match = /^([+-]?)(\d{0,16})(?:\.(\d{0,18}))?$/.exec(raw);
 if (!match || !(match[2] || match[3])) return null;
 const [,sign,whole,fraction=''] = match;
 const scale = currencyScale[currency];
 if (/[1-9]/.test(fraction.slice(scale))) return null;
 const combined = Number((whole || '0') + fraction.slice(0, scale).padEnd(scale, '0')) * (sign === '-' ? -1 : 1);
 return Number.isSafeInteger(combined) && Math.abs(combined) <= moneyLimit ? combined || 0 : null;
}

export function decimal(minor: number | bigint, currency: Currency): string {
 const integer = BigInt(minor);
 const negative = integer < 0n;
 const digits = (negative ? -integer : integer).toString();
 const scale = currencyScale[currency];
 const scaled = digits.padStart(scale + 1, '0');
 const amount = scale ? scaled.slice(0, -scale) + '.' + scaled.slice(-scale) : scaled;
 return (negative ? '-' : '') + amount;
}

export function localDay(now = new Date()): string {
 const pad = (value: number) => String(value).padStart(2, '0');
 return String(now.getFullYear()).padStart(4, '0') + '-' + pad(now.getMonth() + 1) + '-' + pad(now.getDate());
}

export function validDay(value: unknown): value is string {
 if (typeof value !== 'string' || !/^[1-9]\d{3}-\d\d-\d\d$/.test(value)) return false;
 const day = new Date(value + 'T00:00:00Z');
 return Number.isFinite(day.valueOf()) && day.toISOString().slice(0, 10) === value;
}

export function monthRange(month: unknown): [string, string] | null {
 if (typeof month !== 'string' || !validDay(month + '-01') || month >= '9999-12') return null;
 const [year, index] = month.split('-').map(Number);
 return [month + '-01', new Date(Date.UTC(year, index, 1)).toISOString().slice(0, 10)];
}

export type PostingEntry = Pick<Entry, 'accountId' | 'targetId' | 'kind' | 'amountMinor'>;
export function postings(entry: PostingEntry): [string, number][] {
 if (entry.kind === 'transfer') return [[entry.accountId, -entry.amountMinor], [entry.targetId!, entry.amountMinor]];
 return [[entry.accountId, entry.kind === 'expense' ? -entry.amountMinor : entry.amountMinor]];
}

export function categoriesFor(entry: Pick<Entry, 'amountMinor' | 'category' | 'parts'>): Part[] {
 return entry.parts ?? (entry.category ? [{category:entry.category,amountMinor:entry.amountMinor}] : []);
}

export function billDay(start: string, frequency: Schedule['frequency'], index: number): string | null {
 const [year, month, day] = start.split('-').map(Number);
 const target = frequency === 'weekly'
  ? new Date(Date.UTC(year, month - 1, day + 7 * index))
  : new Date(Date.UTC(year, month - 1 + (frequency === 'yearly' ? 12 : 1) * index, 1));
 if (!Number.isFinite(target.valueOf()) || target.getUTCFullYear() > 9999) return null;
 if (frequency !== 'weekly') {
  const last = new Date(Date.UTC(target.getUTCFullYear(), target.getUTCMonth() + 1, 0)).getUTCDate();
  target.setUTCDate(Math.min(day, last));
 }
 return target.toISOString().slice(0,10);
}

export function nextBill(schedule: Pick<Schedule,'day'|'frequency'|'active'>, recorded: ReadonlySet<string>): string | null {
 if (!schedule.active) return null;
 for (let index = 0; index <= recorded.size; index++) {
  const day = billDay(schedule.day,schedule.frequency,index);
  if (!day || !recorded.has(day)) return day;
 }
 return null;
}

export function balances(rows: Iterable<{currency: Currency; minor: number | bigint}>) {
 const totals = new Map<Currency, {assets: bigint; liabilities: bigint}>();
 for (const {currency, minor} of rows) {
  const current = totals.get(currency) ?? { assets: 0n, liabilities: 0n };
  const value = BigInt(minor);
  if (value < 0n) current.liabilities -= value;
  else current.assets += value;
  totals.set(currency, current);
 }
 return totals;
}

export type MonthlyTotals = {income: bigint; expense: bigint; transfers: number; categories: Map<string, bigint>};
export function addToMonth(totals: MonthlyTotals, entry: Pick<Entry, 'kind' | 'amountMinor' | 'category' | 'parts'>) {
 if (entry.kind === 'transfer') totals.transfers++;
 if (entry.kind === 'income') totals.income += BigInt(entry.amountMinor);
 if (entry.kind === 'expense' || entry.kind === 'refund') {
  const sign = entry.kind === 'refund' ? -1n : 1n;
  totals.expense += sign * BigInt(entry.amountMinor);
  for (const {category,amountMinor} of categoriesFor(entry)) totals.categories.set(category, (totals.categories.get(category) ?? 0n) + sign * BigInt(amountMinor));
 }
}
export const emptyMonth = (): MonthlyTotals => ({income: 0n, expense: 0n, transfers: 0, categories: new Map()});
