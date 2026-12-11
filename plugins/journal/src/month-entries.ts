import {useEffect, useRef, useState} from 'react';
import {monthEnd} from './Calendar';
import {type Entry, type JournalClient} from './client';

type MonthPage = {items: Entry[]; cursor: string | null; revision: string; failed: boolean};

export function useMonthEntries(client: JournalClient, scope: readonly number[], revision: string, active: boolean) {
 const [months, setMonths] = useState(new Map<number, MonthPage>());
 const cache = useRef(months);
 useEffect(() => {
  if (!active || !scope.length) return;
  let cancelled = false;
  function publish(month: number, page: MonthPage) {
   const next = new Map(cache.current);
   next.delete(month);
   next.set(month, page);
   for (const cachedMonth of next.keys()) {
    if (next.size <= Math.max(scope.length, 8)) break;
    if (!scope.includes(cachedMonth)) next.delete(cachedMonth);
   }
   cache.current = next;
   setMonths(next);
  }
  void (async () => {
   for (const month of scope) {
    if (cancelled) return;
    const previous = cache.current.get(month);
    if (previous?.revision === revision && (!previous.cursor || previous.failed)) continue;
    const matching = previous?.revision === revision ? previous : undefined;
    const items = [...matching?.items ?? []];
    let cursor = matching?.cursor ?? null;
    try {
     do {
      const page = await client.entries({from: month, through: monthEnd(month)}, cursor ?? undefined);
      if (cancelled) return;
      items.push(...page.items);
      cursor = page.nextCursor;
      if (!cursor || page.items.length && previous?.cursor !== null) {
       publish(month, {items: [...items], cursor, revision, failed: false});
      }
     } while (cursor);
    } catch {
     if (cancelled) return;
     publish(month, {items: previous?.items ?? items, cursor, revision, failed: true});
    }
   }
  })();
  return () => {cancelled = true;};
 }, [active, client, scope, revision]);

 function updateEntry(entryId: string, entry?: Entry) {
  const next = new Map(cache.current);
  for (const [month, page] of next) {
   const belongs = entry && Math.floor(entry.day / 100) === Math.floor(month / 100);
   if (!belongs && !page.items.some(item => item.entryId === entryId)) continue;
   const items = page.items.filter(item => item.entryId !== entryId);
   if (belongs) items.push(entry);
   next.set(month, {...page, items});
  }
  cache.current = next;
  setMonths(next);
 }
 return {months, updateEntry};
}
