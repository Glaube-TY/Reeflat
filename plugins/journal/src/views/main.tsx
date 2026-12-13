import {translate} from '../../i18n/messages.mts';
import {useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState} from 'react';
import {newReeflatId, type Invoke, type ViewLifecycle} from '@reeflat/contracts';
import {SidebarResizeHandle} from '../../../../sdk/plugin/sidebar-react.js';
import {DialogTrigger, type DialogControl} from '../../../../sdk/plugin/dialog-react';
import {Icon} from '../../../../sdk/plugin/icons-react.js';
import {useAssistantNavigation} from '../../../../sdk/plugin/assistant-react';
import {bindBackNavigation} from '../../../../sdk/plugin/gestures.js';
import {notify} from '../../../../sdk/plugin/ui.js';
import {calendarDate, dateInput, dayNumber} from '../dates.js';
import {blankEntry, draftFrom, isRejected, journalClient, moods, type Draft, type Entry, type Mood, type Page, type SaveAttachment, type Translate} from '../client';
import {JournalCalendar, monthEnd, monthStart, moveDay, moveMonth} from '../Calendar';
import {Composer, type CloseEntry} from '../Composer';
import {DayCard, EntryCard} from '../EntryPreview';
import {latestEntryFirst, MoodDot, MoodPicker, moodLabel} from '../MoodPicker';
import {useMonthEntries} from '../month-entries';
import '../view.css';

const displayModes = {stream: "journal.timeline", day: "journal.day", month: "journal.month2"} as const;
type ViewMode = keyof typeof displayModes;
type ToolMode = 'search' | 'memories' | 'trash';
const noMonths: readonly number[] = [];
const noEntries: Entry[] = [];
const latestFirst = (left: Entry, right: Entry) => right.day - left.day || latestEntryFirst(left, right);

function groupEntries(entries: Entry[], group: (entry: Entry) => number) {
 const groups = new Map<number, Entry[]>();
 for (const entry of entries) {
  const key = group(entry);
  const items = groups.get(key);
  if (items) items.push(entry);
  else groups.set(key, [entry]);
 }
 return groups;
}

function MoodFilter({value, onChange, t, mobile = false}: {value: Mood | null; onChange: (mood: Mood | null) => void; t: Translate; mobile?: boolean}) {
 const dialog = useRef<DialogControl>(null);
 const label = t("journal.filterByMood");
 return <DialogTrigger control={dialog} label={label} variant="ghost" size={mobile ? undefined : 'icon'}
  options={{position: mobile ? 'anchor-side' : 'anchor', width: 168}}
  content={() => <MoodPicker value={value} t={t} filter onChange={mood => {
   onChange(mood);
   dialog.current?.close();
  }}/>}>
  <Icon name="reeflat-filter"/>{mobile && label}
 </DialogTrigger>;
}

export default function Journal({invoke, saveAttachment, locale, lifecycle, contentRevision, available, active, readOnly, returnFromDetail}: {
 returnFromDetail?:()=>Promise<void>;
 invoke: Invoke; saveAttachment?: SaveAttachment; locale: 'zh' | 'en'; lifecycle: ViewLifecycle;
 contentRevision: number; available: boolean; active: boolean; readOnly: boolean;
}) {
 const t = useCallback<Translate>((key, parameters) => translate(locale, key, parameters), [locale]);
 const client = useMemo(() => journalClient(invoke), [invoke]);
 const assistant=useAssistantNavigation();
 const today = dayNumber(new Date());
 const [day, setDay] = useState(today);
 const month = monthStart(day);
 const [compact, setCompact] = useState(false);
 const [viewMode, setViewMode] = useState<ViewMode>('stream');
 const [toolMode, setToolMode] = useState<ToolMode | null>(null);
 const [moodFilter, setMoodFilter] = useState<Mood | null>(null);
 const [earlierMonths, setEarlierMonths] = useState<number[]>([]);
 const [seek, setSeek] = useState<number | null>(null);
 const [searchText, setSearchText] = useState('');
 const [query, setQuery] = useState('');
 const [restoring, setRestoring] = useState<string | null>(null);
 const restoreRequests = useRef(new Map<string, string>());
 const restoreBusy = useRef(false);
 const moreDialog = useRef<DialogControl>(null);
 const [view, setView] = useState<{key: string; revision: string; rows: Page<Entry>}>();
 const viewSnapshot = useRef(view);
 viewSnapshot.current = view;
 const [loading, setLoading] = useState(false);
 const [readError, setReadError] = useState(false);
 const [draftError, setDraftError] = useState(false);
 const [draftReady, setDraftReady] = useState(false);
 const [version, refresh] = useState(0);
 const revision = contentRevision + ':' + version;
 const key = toolMode === 'search' ? 'search:' + query : toolMode === 'trash' ? 'trash' : (toolMode ?? viewMode) + ':' + day;
 const currentView = useRef(key);
 currentView.current = key;
 const load = useCallback((cursor?: string) => toolMode === 'search' ? client.find(query, cursor) :
  client.entries(toolMode === 'trash' ? {deleted: true} : toolMode === 'memories' ? {anniversary: day % 10000, before: day} : {day}, cursor),
 [client, toolMode, day, query]);
 const [session, setSession] = useState(() => ({item: draftFrom(blankEntry(today)), recovered: false}));
 const [writing, setWriting] = useState(false);
 const [jotPending, setJotPending] = useState(false);
 const [jotMood, setJotMood] = useState<Mood | null>(null);
 const [retained, setRetained] = useState<Draft | null>(null);
 const root = useRef<HTMLElement>(null);
 const reading = useRef<HTMLElement>(null);
 const closeRef = useRef<CloseEntry>(undefined);
 const moving = useRef(false);
 const generation = useRef(0);
 const lastSaved = useRef<{day: number; entryId: string}>(undefined);
 const editorScroll = useRef(0);
 const scrollByView = useRef(new Map<string, number>());
 const nextScroll = useRef<number | null>(null);
 const rows = view?.key === key ? view.rows : undefined;
 const canRead = active && available && !writing;
 const showSidebar = !toolMode && viewMode !== 'month' && !writing;
 const monthScope = useMemo(() => {
  if (toolMode) return noMonths;
  if (viewMode === 'stream') return [month, ...earlierMonths];
  return viewMode === 'month' || !compact ? [month] : noMonths;
 }, [toolMode, viewMode, month, earlierMonths, compact]);
 const {months, updateEntry} = useMonthEntries(client, monthScope, revision, canRead);
 const monthPage = months.get(month);
 const monthItems = monthPage?.items ?? noEntries;
 const monthDates = useMemo(() => groupEntries(monthItems, item => item.day), [monthItems]);
 const overviewDates = useMemo(() => groupEntries(monthItems.filter(item => !moodFilter || item.mood === moodFilter).sort(latestFirst), item => item.day),
  [monthItems, moodFilter]);
 const streamDates = useMemo(() => {
  if (viewMode !== 'stream' || toolMode) return new Map<number, Entry[]>();
  const items = monthScope.flatMap(value => months.get(value)?.items ?? noEntries);
  return groupEntries(items.sort(latestFirst), item => item.day);
 }, [viewMode, toolMode, monthScope, months]);
 const matchingDates = useMemo(() => {
  if (!moodFilter) return streamDates;
  const matching = new Map<number, Entry[]>();
  for (const [groupDay, items] of streamDates) {
   const visible = items.filter(item => item.mood === moodFilter);
   if (visible.length) matching.set(groupDay, visible);
  }
  return matching;
 }, [streamDates, moodFilter]);
 const list = useMemo(() => {
  const items = (rows?.items ?? noEntries).filter(item => !moodFilter || item.mood === moodFilter);
  if (toolMode === 'memories') return items.sort(latestFirst);
  if (!toolMode && viewMode === 'day') return items.sort((left, right) => left.minutes - right.minutes || left.entryId.localeCompare(right.entryId));
  return items;
 }, [rows, toolMode, viewMode, moodFilter]);
 const needsPage = !!toolMode || viewMode === 'day';
 const canWrite = !readOnly && available && draftReady && !retained;
 const inlineToday = !writing && !toolMode && viewMode === 'stream' && month === monthStart(today) && (canWrite || jotPending);
 const historicalDates = [...matchingDates].filter(([groupDay]) => !inlineToday || groupDay !== today);

 const directEntry=useRef<string|undefined>(undefined);
 useLayoutEffect(() => {
  const viewRoot = root.current!;
  const resize = () => setCompact(viewRoot.clientWidth <= 680);
  resize();
  const observer = new ResizeObserver(resize);
  observer.observe(viewRoot);
  return () => observer.disconnect();
 }, []);
 useLayoutEffect(() => {
  if (nextScroll.current === null || !reading.current) return;
  reading.current.scrollTop = nextScroll.current;
  nextScroll.current = null;
 });
 useLayoutEffect(() => {
  if (seek === null || writing || toolMode || viewMode !== 'stream') return;
  const group = reading.current?.querySelector('[data-journal-day="' + seek + '"]');
  if (group) {
   group.scrollIntoView({block: 'start', behavior: scrollBehavior()});
   setSeek(null);
  } else if (monthPage && !monthPage.cursor && !monthPage.failed) {
   nextScroll.current = 0;
   setViewMode('day');
   setSeek(null);
  }
 }, [seek, writing, toolMode, viewMode, matchingDates, inlineToday, monthPage]);

 useEffect(() => {
  if (!canRead || !needsPage || toolMode === 'search' && !query) return;
  if (viewSnapshot.current?.key === key && viewSnapshot.current.revision === revision) {
   setLoading(false);
   setReadError(false);
   return;
  }
  const serial = ++generation.current;
  setReadError(false);
  setLoading(true);
  const previous = viewSnapshot.current;
  const savedEntry = !toolMode && viewMode === 'day' && lastSaved.current?.day === day ? lastSaved.current : undefined;
  async function loadVisible() {
   let page = await load();
   const previousCount = !toolMode && previous?.key === key ? previous.rows.items.length : 0;
   while (generation.current === serial && page.nextCursor &&
       (page.items.length < previousCount || savedEntry && !page.items.some(entry => entry.entryId === savedEntry.entryId))) {
    const next = await load(page.nextCursor);
    page = {items: [...page.items, ...next.items], nextCursor: next.nextCursor};
   }
   return page;
  }
  void loadVisible().then(page => {
   if (generation.current !== serial) return;
   if (savedEntry === lastSaved.current) lastSaved.current = undefined;
   setView({key, revision, rows: page});
  }).catch(() => {
   if (generation.current !== serial) return;
   setReadError(true);
   notify(t("journal.cannotReadJournalEntries"), {tone: 'error', key: 'journal-read'});
  }).finally(() => {if (generation.current === serial) setLoading(false);});
  return () => {generation.current++;};
 }, [canRead, needsPage, load, key, revision, toolMode, viewMode, day, query, t]);

 useEffect(() => {
  if (!active || !available || draftReady || draftError) return;
  let live = true;
  void client.readDraft().then(value => {
   if (!live) return;
   setRetained(value);
   setDraftReady(true);
  }).catch(() => {if (live) setDraftError(true);});
  return () => {live = false;};
 }, [client, active, available, draftReady, draftError]);

 async function more() {
  if (loading || !rows?.nextCursor) return;
  const serial = generation.current;
  setLoading(true);
  try {
   const page = await load(rows.nextCursor);
   if (serial === generation.current && key === currentView.current)
    setView({key, revision, rows: {items: [...rows.items, ...page.items], nextCursor: page.nextCursor}});
  } catch {
   if (serial === generation.current) setReadError(true);
  } finally {
   if (serial === generation.current) setLoading(false);
  }
 }

 function scrollBehavior(): ScrollBehavior {
  return matchMedia('(prefers-reduced-motion: reduce)').matches ? 'instant' : 'smooth';
 }

 function rememberScroll() {
  scrollByView.current.set(toolMode ?? viewMode, reading.current?.scrollTop ?? 0);
 }

 function chooseMode(value: ViewMode) {
  if (value === viewMode && !toolMode) return;
  rememberScroll();
  nextScroll.current = scrollByView.current.get(value) ?? 0;
  setSeek(null);
  setToolMode(null);
  setViewMode(value);
 }

 function toggleTool(value: ToolMode) {
  const next = toolMode === value ? null : value;
  rememberScroll();
  nextScroll.current = scrollByView.current.get(next ?? viewMode) ?? 0;
  setSeek(null);
  setToolMode(next);
 }

 function selectDate(value: number) {
  if (monthStart(value) !== month) setEarlierMonths([]);
  setDay(value);
 }

 function navigateDate(value: number) {
  setSeek(null);
  selectDate(value);
  reading.current?.scrollTo({top: 0, behavior: value === day ? scrollBehavior() : 'instant'});
 }

 function changeMonth(value: number) {
  const start = monthStart(value);
  navigateDate(start + Math.min(day % 100, monthEnd(start) % 100) - 1);
 }

 function selectCalendarDay(value: number) {
  if (viewMode === 'stream') {
   selectDate(value);
   setSeek(value);
  } else {
   selectDate(value);
   if (viewMode === 'month' && !compact) chooseMode('day');
  }
 }

 function goToday() {
  if (toolMode) chooseMode(viewMode);
  navigateDate(dayNumber(new Date()));
 }

 function enterEditor() {
  editorScroll.current = reading.current?.scrollTop ?? 0;
  nextScroll.current = 0;
  setWriting(true);
 }

 function resetEditor() {
  nextScroll.current = editorScroll.current;
  setWriting(false);
  setJotPending(false);
  setSession({item: draftFrom(blankEntry(today)), recovered: false});
 }

 async function closeEditor() {
  if(returnFromDetail&&session.item.entryId===directEntry.current){await returnFromDetail().catch(()=>{});return;}
  if (moving.current || !closeRef.current) return;
  moving.current = true;
  try {
   const result = await closeRef.current();
   if (!result.allowed) return;
   if (result.retained) setRetained(result.retained);
   resetEditor();
  } finally {
   moving.current = false;
  }
 }

 useEffect(()=>{
  if(writing&&root.current)return bindBackNavigation(root.current,closeEditor,()=>available&&active);
 },[writing,available,active,session.item.entryId,returnFromDetail]);
 async function canOpenEditor() {
  const result = await closeRef.current?.();
  if (!result?.allowed) return false;
  if (result.retained) {
   notify(t("journal.saveYourJotOrExpandItFirst"), {key: 'journal-open-with-jot', tone: 'info'});
   return false;
  }
  return true;
 }

 async function openSaved(summary: Pick<Entry,'entryId'>) {
  if (moving.current) return;
  moving.current = true;
  const selection = currentView.current;
  try {
   const value = await client.entry(summary.entryId);
   if (selection !== currentView.current) return;
   if (!value) throw Error('not_found');
   if (!await canOpenEditor() || selection !== currentView.current) return;
   setSession({item: draftFrom(value), recovered: false});
   enterEditor();
   return true;
  } catch {
   notify(t("journal.cannotOpenThisEntry"), {tone: 'error', key: 'journal-entry-read'});
  } finally {
   moving.current = false;
  }
 }

 const openDetail=useRef(openSaved);
 openDetail.current=openSaved;
 useEffect(()=>lifecycle.onDetail?.(async(operation,{id})=>{
  if(operation!=='open-source-entry'||!await openDetail.current({entryId:id}))throw Error('navigation_unavailable');
  directEntry.current=id;
 }),[lifecycle]);

 const share=assistant?(entry:Entry)=>assistant.share({pluginKey:'journal',entityId:entry.entryId,title:dateInput(entry.day)+' '+t("journal.journal")}):undefined;

 async function writeOnDay(value: number) {
  if (moving.current || !canWrite) return;
  moving.current = true;
  const selection = currentView.current;
  try {
   if (!await canOpenEditor() || selection !== currentView.current) return;
   if (viewMode !== 'stream') selectDate(value);
   setSession({item: draftFrom(blankEntry(value)), recovered: false});
   enterEditor();
  } finally {
   moving.current = false;
  }
 }

 async function restore(item: Entry) {
  if (restoreBusy.current || readOnly) return;
  restoreBusy.current = true;
  setRestoring(item.entryId);
  const previous = restoreRequests.current.get(item.entryId);
  const requestId = previous ?? newReeflatId();
  try {
   if (!previous) {
    restoreRequests.current.set(item.entryId, requestId);
    try { await client.restore(item, requestId); }
    catch (error) {
     if (isRejected(error)) {
      restoreRequests.current.delete(item.entryId);
      throw error;
     }
     const outcome = await client.outcome(requestId, item);
     if (outcome?.outcome !== 'confirmed') throw error;
    }
   } else {
    const outcome = await client.outcome(requestId, item);
    if (outcome?.outcome === 'rejected') restoreRequests.current.delete(item.entryId);
    if (outcome?.outcome !== 'confirmed') throw Error('unconfirmed');
   }
   restoreRequests.current.delete(item.entryId);
   setView(current => current && {...current, rows: {...current.rows, items: current.rows.items.filter(row => row.entryId !== item.entryId)}});
   notify(t("journal.restoredToItsOriginalDate"), {tone: 'success', key: 'journal-restore', duration: 3500});
   refresh(value => value + 1);
  } catch {
   notify(t("journal.couldNotConfirmTheRestore"), {tone: 'error', key: 'journal-restore'});
  } finally {
   restoreBusy.current = false;
   setRestoring(null);
  }
 }

 async function recover() {
  if (moving.current || readOnly) return;
  moving.current = true;
  try {
   const value = retained ?? await client.recoverDraft() ?? await client.readDraft();
   setDraftError(false);
   setDraftReady(true);
   if (!value) return;
   setRetained(null);
   selectDate(value.day);
   setSession({item: value, recovered: true});
   enterEditor();
  } catch {
   setDraftError(true);
   notify(t("journal.cannotOpenTheDraft"), {tone: 'error', key: 'journal-draft'});
  } finally {
   moving.current = false;
  }
 }

 function saved(entry: Entry) {
  if (!toolMode && viewMode === 'day') lastSaved.current = {day: entry.day, entryId: entry.entryId};
  setRetained(value => value?.entryId === entry.entryId ? null : value);
  const summary = {...entry, body: [...entry.body.slice(0, 720)].slice(0, 360).join('')};
  updateEntry(entry.entryId, summary);
  setView(previous => {
   if (!previous || previous.key !== key || toolMode || viewMode !== 'day') return previous;
   const items = previous.rows.items.filter(item => item.entryId !== entry.entryId);
   if (entry.day === day) items.push(summary);
   return {...previous, rows: {...previous.rows, items}};
  });
  if (writing && viewMode === 'day' && !toolMode && entry.day !== day) selectDate(entry.day);
  refresh(value => value + 1);
 }

 function removed(entryId: string) {
  resetEditor();
  updateEntry(entryId);
  setView(current => current && {...current, rows: {...current.rows, items: current.rows.items.filter(item => item.entryId !== entryId)}});
  refresh(value => value + 1);
 }

 const aria = (key: Parameters<Translate>[0]) => ({'aria-label': t(key), title: t(key)});
 const selectedDate = calendarDate(day);
 const previousDay = moveDay(day, -1);
 const nextDay = moveDay(day, 1);
 const dayFormat = new Intl.DateTimeFormat(locale, {month: 'long', day: 'numeric'});
 const weekday = new Intl.DateTimeFormat(locale, {weekday: 'short'});
 const monthSummary = Object.keys(moods).map(mood => ({
  mood: mood as Mood, count: monthItems.filter(entry => entry.mood === mood).length,
 })).filter(item => item.count);
 const monthProblems = monthScope.some(value => months.get(value)?.failed);
 const lastStreamMonth = earlierMonths.at(-1) ?? month;
 const previousStreamMonth = moveMonth(lastStreamMonth, -1);
 const lastStreamPage = months.get(lastStreamMonth);
 const showStream = !toolMode && viewMode === 'stream';
 const showMonth = !toolMode && viewMode === 'month';
 const showDay = !toolMode && viewMode === 'day';
 const currentMonthEntries = overviewDates.get(day) ?? noEntries;
 const memories = toolMode === 'memories' ? groupEntries(list, entry => Math.floor(entry.day / 10000)) : undefined;
 const targetDay = viewMode === 'stream' ? today : day;
 const jotDateVisible = viewMode === 'stream' && month !== monthStart(today);

 function entries(items: Entry[], showDate = false, groupMood?: Mood | null) {
  return <ul className="journal-entries" aria-label={t("journal.journalEntries")}>
   {items.map(entry => <EntryCard key={entry.entryId} entry={entry} client={client} t={t} showDate={showDate} groupMood={groupMood} onOpen={openSaved} onShare={share}
    restore={toolMode === 'trash' ? {pending: restoreRequests.current.has(entry.entryId), disabled: readOnly || restoring !== null, run: restore} : undefined}/>)}
  </ul>;
 }
 const dayEntries = (items: Entry[], mood: Mood | null) => entries(items, false, mood);

 return <section ref={root} className="journal" aria-label={t("journal.journal")} data-writing={writing} data-view={viewMode}>
  <header className="journal-toolbar" hidden={writing}>
   <div className="journal-toolbar-start">
    <div data-rf-ui="segmented" role="group" aria-label={t("journal.journalView")}>
     {(Object.keys(displayModes) as ViewMode[]).map(mode => <button key={mode} type="button" data-rf-size="sm"
      aria-pressed={viewMode === mode && !toolMode} onClick={() => chooseMode(mode)}>{t(displayModes[mode])}</button>)}
    </div>
    <button type="button" className="journal-today" data-rf-variant="ghost" onClick={goToday}>{t("journal.today2")}</button>
   </div>
   <div className="journal-toolbar-tools">
    <div className="journal-desktop-tools">
     <MoodFilter value={moodFilter} onChange={setMoodFilter} t={t}/>
    </div>
    <button type="button" data-rf-variant="ghost" data-rf-size="icon" {...aria("journal.searchJournal")}
     aria-pressed={toolMode === 'search'} onClick={() => toggleTool('search')}><Icon name="reeflat-search"/></button>
    <div className="journal-desktop-tools">
     <button type="button" data-rf-variant="ghost" data-rf-size="icon" {...aria("journal.onThisDay")}
      aria-pressed={toolMode === 'memories'} onClick={() => toggleTool('memories')}><Icon name="reeflat-bookmark"/></button>
     <button type="button" data-rf-variant="ghost" data-rf-size="icon" {...aria("journal.recentlyDeleted")}
      aria-pressed={toolMode === 'trash'} onClick={() => toggleTool('trash')}><Icon name="reeflat-delete"/></button>
    </div>
    <div className="journal-mobile-tools">
     <DialogTrigger control={moreDialog} label={t("journal.moreJournalActions")} variant="ghost" size="icon"
      options={{position: 'anchor', width: 204}} content={() => <div className="journal-more-tools">
       <MoodFilter value={moodFilter} onChange={setMoodFilter} t={t} mobile/>
       <button type="button" data-rf-variant="ghost" aria-pressed={toolMode === 'memories'} onClick={() => {
        moreDialog.current?.close(); toggleTool('memories');
       }}><Icon name="reeflat-bookmark"/>{t("journal.onThisDay")}</button>
       <button type="button" data-rf-variant="ghost" aria-pressed={toolMode === 'trash'} onClick={() => {
        moreDialog.current?.close(); toggleTool('trash');
       }}><Icon name="reeflat-delete"/>{t("journal.recentlyDeleted")}</button>
      </div>}>
      <Icon name="reeflat-more"/>
     </DialogTrigger>
    </div>
   </div>
  </header>
  <div className="journal-layout" data-sidebar={showSidebar}>
   <main className="journal-reading" ref={reading}>
    <div className="journal-browse-heading" hidden={writing}>
     {retained && <div className="journal-recovery">
      <button type="button" data-rf-variant="ghost" disabled={readOnly} onClick={() => void recover()}>
       <Icon name="reeflat-undo" size={16}/>{t("journal.restoreDraft")}
      </button>
     </div>}
     {draftError && <p className="journal-feedback" role="alert">{t("journal.cannotReadTheDraft")}
      <button type="button" data-rf-variant="text" disabled={readOnly} onClick={() => void recover()}>{t("journal.recoverDraft")}</button>
     </p>}
     {toolMode === 'search' && <form className="journal-search" role="search" onSubmit={event => {
      event.preventDefault();
      const value = searchText.trim();
      if (value === query) refresh(number => number + 1);
      else setQuery(value);
     }}>
      <input type="search" {...aria("journal.findInEntries")} placeholder={t("journal.searchEntries")} value={searchText}
       autoFocus maxLength={160} onChange={event => {setSearchText(event.target.value); if (!event.target.value) setQuery('');}}/>
      <button type="submit" data-rf-variant="ghost" data-rf-size="icon" {...aria("journal.search")} disabled={!searchText.trim()}><Icon name="reeflat-search"/></button>
     </form>}
     {toolMode === 'memories' && <div className="journal-heading"><h2>{t("journal.onThisDay")}</h2><span>{dayFormat.format(selectedDate)}</span></div>}
     {toolMode === 'trash' && <div className="journal-heading"><h2>{t("journal.recentlyDeleted")}</h2></div>}
     {moodFilter && <div className="journal-filter-tag">
      <button type="button" data-rf-ui="tag" data-rf-size="sm" data-rf-variant="ghost" aria-label={t("journal.clearMoodFilter")}
       onClick={() => setMoodFilter(null)}><MoodDot mood={moodFilter}/>{moodLabel(moodFilter, t)}<Icon name="reeflat-close" size={14}/></button>
     </div>}
     {showDay && <div className="journal-day-heading">
      <div className="journal-heading">
       <h2>{dayFormat.format(selectedDate)}</h2>
       <span>{t('journal.calendarYear', [selectedDate.getFullYear()])} · {weekday.format(selectedDate)}</span>
      </div>
      <div className="journal-date-navigation">
       <button type="button" className="journal-day-calendar" data-rf-variant="ghost" data-rf-size="icon" {...aria("journal.chooseDate")}
        onClick={() => chooseMode('month')}><Icon name="reeflat-calendar"/></button>
       <button type="button" data-rf-variant="ghost" data-rf-size="icon" {...aria("journal.previousDay")}
        disabled={previousDay === null} onClick={() => previousDay !== null && navigateDate(previousDay)}><Icon name="reeflat-chevron-left" size={16}/></button>
       <button type="button" data-rf-variant="ghost" data-rf-size="icon" {...aria("journal.nextDay")}
        disabled={nextDay === null} onClick={() => nextDay !== null && navigateDate(nextDay)}><Icon name="reeflat-chevron-right" size={16}/></button>
      </div>
     </div>}
    </div>
    {showMonth && <div className="journal-overview" hidden={writing}>
     <JournalCalendar month={month} day={day} today={today} locale={locale} t={t} rows={overviewDates}
      overview={{openEntry: openSaved, writeEntry: canWrite && !jotPending ? writeOnDay : undefined}} onMonth={changeMonth} onDay={selectCalendarDay}/>
     <h2 className="journal-overview-date">{dayFormat.format(selectedDate)} <span>· {weekday.format(selectedDate)}</span></h2>
    </div>}
    <div className="journal-feed" data-overview={showMonth}>
     <DayCard day={today} today={today} locale={locale} t={t} items={matchingDates.get(today) ?? noEntries} allItems={streamDates.get(today) ?? noEntries}
      paper={inlineToday} timeline={inlineToday ? {first: true, last: !historicalDates.length} : undefined} jotMood={jotMood} renderEntries={dayEntries}>
      <div className="journal-entry-workspace" data-pending={jotPending} data-auxiliary={!!toolMode} data-inline={inlineToday}
       hidden={!writing && !canWrite && !jotPending}>
       <Composer key={session.item.entryId} initial={session.item} recovered={session.recovered} jot={!writing} targetDay={targetDay}
        showTargetDay={jotDateVisible} client={client} t={t} locale={locale} readOnly={!canWrite} lifecycle={lifecycle}
        closeRef={closeRef} onSaved={saved} onRemove={removed} onClose={() => void closeEditor()} onExpand={enterEditor}
        onJotPending={setJotPending} onJotMood={setJotMood} saveAttachment={saveAttachment} onShare={share}/>
      </div>
     </DayCard>
     <div hidden={writing}>
      {showStream && <>
       {historicalDates.map(([groupDay, items], index) => <DayCard key={groupDay} day={groupDay} today={today} locale={locale} t={t}
        items={items} allItems={streamDates.get(groupDay)} timeline={{first: !inlineToday && !index, last: index === historicalDates.length - 1}}
        onWrite={groupDay !== today && canWrite && !jotPending ? () => void writeOnDay(groupDay) : undefined} renderEntries={dayEntries}/>)}
       {monthPage && !monthPage.cursor && !monthPage.failed && !matchingDates.size && (!inlineToday || moodFilter) &&
        <p className="journal-feedback">{moodFilter ? t("journal.noEntriesMatchTheMoodFilter") : t("journal.noEntriesThisMonth")}</p>}
       {lastStreamPage && !lastStreamPage.cursor && !lastStreamPage.failed && previousStreamMonth !== null &&
        <button type="button" className="journal-load-more" data-rf-variant="text"
         onClick={() => setEarlierMonths(values => [...values, monthStart(previousStreamMonth)])}>
         {earlierMonths.length ? t("journal.loadEarlierEntries") : t("journal.viewPreviousMonth")}
        </button>}
      </>}
      {showMonth && <div className="journal-overview-entries">
       {!!currentMonthEntries.length && entries(currentMonthEntries)}
       {monthPage && !monthPage.cursor && !monthPage.failed && !currentMonthEntries.length &&
        <p className="journal-feedback">{moodFilter ? t("journal.noEntriesMatchTheMoodFilter") : t("journal.noEntriesForThisDay")}</p>}
      </div>}
      {needsPage && <>
       {memories ? [...memories].map(([year, items]) => <section className="journal-group" key={year}>
        <header><h2>{t("journal.calendarYear", [year])}</h2></header>
        {entries(items)}
       </section>) : !!list.length && (showDay ?
        <DayCard day={day} today={today} locale={locale} t={t} items={list} allItems={rows?.items} renderEntries={dayEntries}/> :
        entries(list, !!toolMode))}
       {!loading && rows && !rows.nextCursor && !list.length && !readError && (toolMode !== 'search' || !!query) &&
        <p className="journal-feedback">{moodFilter ? t("journal.noEntriesMatchTheMoodFilter") :
         toolMode === 'search' ? t("journal.noMatchingEntries") : toolMode === 'trash' ? t("journal.noDeletedEntries") :
         toolMode === 'memories' ? t("journal.noPastEntriesOnThisDate") : t("journal.noEntriesForThisDay")}</p>}
       {rows?.nextCursor && <button type="button" className="journal-load-more" data-rf-variant="text" disabled={loading}
        onClick={() => void more()}>{t("journal.moreEntries2")}</button>}
      </>}
      {(needsPage && loading && !list.length || showStream && !lastStreamPage?.failed && (!lastStreamPage || lastStreamPage.cursor) ||
        showMonth && !monthPage?.failed && (!monthPage || monthPage.cursor)) &&
       <p className="journal-feedback" role="status">{toolMode === 'search' ? t("journal.searching") : t("journal.loadingEntries")}</p>}
      {(monthProblems || needsPage && readError) && <p className="journal-feedback" role="alert">{t("journal.readingIncomplete")}
       <button type="button" data-rf-variant="text" onClick={() => refresh(value => value + 1)}>{t("journal.retry")}</button>
      </p>}
     </div>
    </div>
   </main>
   <aside className="journal-date-sidebar" hidden={!showSidebar} aria-label={t("journal.journalCalendar")}>
    <div className="journal-calendar-content">
     <JournalCalendar month={month} day={day} today={today} locale={locale} t={t} rows={monthDates} onMonth={changeMonth} onDay={selectCalendarDay}/>
     <div className="journal-month-summary">
      {monthPage && !monthPage.cursor && !monthPage.failed && <>
       <p>{monthItems.length ? t(monthDates.size === 1 ? (monthItems.length === 1 ? "journal.monthSummaryOneDayOneEntry" : "journal.monthSummaryOneDayManyEntries") : (monthItems.length === 1 ? "journal.monthSummaryManyDaysOneEntry" : "journal.monthSummaryManyDaysManyEntries"), [monthDates.size, monthItems.length]) :
        t("journal.noEntriesThisMonth")}</p>
       {!!monthSummary.length && <div className="journal-month-moods" role="group" aria-label={t("journal.moodsThisMonth")}>
        {monthSummary.map(({mood, count}) => <button key={mood} type="button" data-mood={mood} data-rf-variant="ghost" aria-pressed={moodFilter === mood}
         onClick={() => setMoodFilter(current => current === mood ? null : mood)}>
         <MoodDot mood={mood}/><span>{moodLabel(mood, t)}</span><strong>{count}</strong>
        </button>)}
       </div>}
      </>}
     </div>
    </div>
    <SidebarResizeHandle name="journal-sidebar" edge="start" label={t("journal.resizeCalendar")} min={260} max={420}/>
   </aside>
  </div>
 </section>;
}
