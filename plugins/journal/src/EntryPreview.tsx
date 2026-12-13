import {Icon} from '../../../sdk/plugin/icons-react.js';
import {memo, useEffect, useMemo, useRef, useState, type ReactNode} from 'react';
import {referenceTitle} from '../../../packages/markdown/src/references';
import {structureParser} from '../../../packages/markdown/src/structure';
import {AttachmentIcon, journalImage} from './Attachments';
import {type Entry, type JournalClient, type Mood, type Translate} from './client';
import {calendarDate, dateInput, timeLabel} from './dates.js';
import {dominantMood, MoodDot, moodLabel, moodSequence} from './MoodPicker';

export function entryPreview(body: string) {
 const images = new Map<string, string>();
 const attachments = new Set<string>();
 const blocks: string[] = [];
 let previousEnd = 0;
 for (const token of structureParser.parse(body, {})) {
  let text = '';
  if (token.type === 'inline') {
   for (const part of token.children ?? []) {
    const assetId = referenceTitle(String(part.attrGet('title') ?? ''))?.[2];
    if (part.type === 'image' && assetId) {
     images.set(assetId, part.content);
    } else if (part.type === 'link_open' && assetId) {
     attachments.add(assetId);
    } else if (part.type === 'softbreak' || part.type === 'hardbreak') {
     text += '\n';
    } else if (['text', 'code_inline', 'image', 'rf_wikilink'].includes(part.type)) {
     text += part.content;
    }
   }
  } else if (token.type === 'code_block' || token.type === 'fence') {
   text = token.content;
  }
  if (!text.trim()) continue;
  if (blocks.length && token.map && token.map[0] > previousEnd) blocks.push('');
  previousEnd = token.map?.[1] ?? previousEnd;
  blocks.push(text.trim());
 }
 return {text: blocks.join('\n'), images: [...images].slice(0, 3), attachments: attachments.size};
}

function EntryThumbnails({images, client, t}: {images: [string, string][]; client: JournalClient; t: Translate}) {
 const region = useRef<HTMLSpanElement>(null);
 const [visible, setVisible] = useState(false);
 const [urls, setUrls] = useState<(string | null)[]>([]);
 useEffect(() => {
  const observer = new IntersectionObserver(([entry]) => setVisible(entry.isIntersecting), {rootMargin: '80px'});
  observer.observe(region.current!);
  return () => observer.disconnect();
 }, []);
 useEffect(() => {
  if (!visible) return;
  let cancelled = false;
  void (async () => {
   const next: (string | null)[] = [];
   for (const [id] of images) {
    next.push(await journalImage(client, id).catch(() => null));
    if (cancelled) return;
   }
   setUrls(next);
  })();
  return () => {cancelled = true; setUrls([]);};
 }, [visible, images, client]);
 return <span ref={region} className="journal-thumbnails">
  {urls.map((url, index) => url ? <img key={images[index][0]} src={url} alt={images[index][1] || t("journal.attachedImage")}/> : null)}
 </span>;
}

export const EntryCard = memo(function EntryCard({entry, client, t, showDate, groupMood, onOpen, restore, onShare}: {
 entry: Entry; client: JournalClient; t: Translate; showDate?: boolean; groupMood?: Mood | null; onOpen: (entry: Entry) => void;
 restore?: {disabled: boolean; pending: boolean; run: (entry: Entry) => void};
 onShare?: (entry:Entry)=>void;
}) {
 const preview = useMemo(() => entryPreview(entry.body), [entry.body]);
 const contents = <>
  <span className="journal-row-meta">
   {showDate && <time dateTime={dateInput(entry.day)}>{dateInput(entry.day)}</time>}
   <time dateTime={timeLabel(entry.minutes)}>{timeLabel(entry.minutes)}</time>
   {entry.mood && entry.mood !== groupMood && <span className="journal-mood"><MoodDot mood={entry.mood}/><span>{moodLabel(entry.mood, t)}</span></span>}
  </span>
  <span className="journal-row-body">
   {!!preview.text && <span className="journal-excerpt">{preview.text}</span>}
   {!!preview.images.length && !restore && <EntryThumbnails images={preview.images} client={client} t={t}/>}
   {!!preview.attachments && <span className="journal-attachment-count" aria-label={t("journal.attachments", [preview.attachments])}>
    <AttachmentIcon size={14}/>{preview.attachments}
   </span>}
  </span>
 </>;
 return restore ? <li className="journal-deleted">
  <div className="journal-row">{contents}</div>
  <button type="button" data-rf-variant="text" disabled={restore.disabled} onClick={() => restore.run(entry)}>
   {restore.pending ? t("journal.checkRestore") : t("journal.restore")}
  </button>
 </li> : <li className={onShare?'journal-entry-with-share':undefined}>
  <button type="button" className="journal-row" data-rf-variant="ghost" onClick={() => onOpen(entry)}>{contents}</button>
  {onShare&&<button type="button" className="journal-share" data-rf-variant="ghost" data-rf-size="icon" aria-label={t("journal.shareWithAssistant")} title={t("journal.shareWithAssistant")} onClick={()=>onShare(entry)}><Icon name="reeflat-assistant"/></button>}
 </li>;
});

type TimelinePosition = {first: boolean; last: boolean};

export function DayCard({day, today, locale, t, items, allItems = items, timeline, paper = true, jotMood, onWrite, renderEntries, children}: {
 day: number; today: number; locale: 'zh' | 'en'; t: Translate;
 items: Entry[]; allItems?: Entry[]; timeline?: TimelinePosition; paper?: boolean; jotMood?: Mood | null;
 onWrite?: () => void; renderEntries: (items: Entry[], mood: Mood | null) => ReactNode; children?: ReactNode;
}) {
 const [expanded, setExpanded] = useState(false);
 const date = calendarDate(day);
 const year = date.getFullYear() === Math.floor(today / 10000) ? undefined : 'numeric';
 const period = new Intl.DateTimeFormat(locale, {month: 'short', weekday: 'short', year}).format(date);
 const fullDate = new Intl.DateTimeFormat(locale, {month: 'short', day: 'numeric', weekday: 'short', year}).format(date);
 const mood = jotMood ?? dominantMood(allItems);
 const sequence = moodSequence(allItems);
 const isToday = day === today;
 const clipped = !!timeline && items.length > 3;
 return <section className={timeline ? 'journal-timeline-row' : 'journal-day-section'} data-paper={paper}
  data-journal-day={timeline ? day : undefined} data-first={timeline?.first || undefined} data-last={timeline?.last || undefined}
  aria-label={paper ? fullDate : undefined}>
  {timeline && <>
   <div className="journal-date-tick">
    <time dateTime={dateInput(day)} aria-label={fullDate}>
     <strong>{String(date.getDate()).padStart(2, '0')}</strong>
     <small>{period}</small>
    </time>
    {isToday && <small className="journal-today-mark">{t("journal.today2")}</small>}
   </div>
   <div className="journal-axis" aria-hidden="true">
    <span className="journal-node" data-mood={mood ?? undefined} data-today={isToday || undefined}/>
   </div>
  </>}
  <div className={paper ? 'journal-day-card' : 'journal-plain-day'} data-mood={paper ? mood ?? undefined : undefined}>
   {paper && <header className="journal-paper-heading">
    <div className="journal-paper-info">
     <time className="journal-paper-date" dateTime={dateInput(day)}>{fullDate}{isToday && <small className="journal-today-mark">{t("journal.today2")}</small>}</time>
     {mood && <span className="journal-mood-stamp"><MoodDot mood={mood}/>{moodLabel(mood, t)}</span>}
     {sequence.length > 1 && <span className="journal-mood-sequence">{sequence.map(value => moodLabel(value, t)).join(' → ')}</span>}
    </div>
    {(items.length > 0 || onWrite) && <div className="journal-paper-actions">
     {items.length > 0 && <span>{t(items.length === 1 ? "journal.entryCountOne" : "journal.entryCountMany", [items.length])}</span>}
     {onWrite && <button type="button" data-rf-variant="text" onClick={onWrite}>{t("journal.addPastEntry")}</button>}
    </div>}
   </header>}
   {children}
   {paper && items.length > 0 && renderEntries(clipped && !expanded ? items.slice(0, 3) : items, mood)}
   {paper && clipped && <div className="journal-day-expand">
    <button type="button" data-rf-variant="text" aria-expanded={expanded} onClick={() => setExpanded(value => !value)}>
     {expanded ? t("journal.collapseDay") : t("journal.expandDay", [items.length - 3])}
    </button>
   </div>}
  </div>
 </section>;
}
