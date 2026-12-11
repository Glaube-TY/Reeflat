import {localizedLabels, translate} from '../i18n/messages.mts';
import {createRefreshQueue} from '../../../sdk/plugin/sync.js';
import {notify, openDialog} from '../../../sdk/plugin/ui.js';
import {createIcon} from '../../../sdk/plugin/icons.js';
import {addDays, dayKey, timeAt} from './dates.js';
import {button, eventCard, node} from './layout.js';
import {mountGrid} from './week.js';

const modes = {
  day:['timeGridDay',"calendar.mode.day"],
  week:['timeGridWeek',"calendar.mode.week"],
  month:['dayGridMonth',"calendar.mode.month"],
  year:['multiMonthYear',"calendar.mode.year"],
};
const ownSource = {key:'calendar',name:localizedLabels("calendar.events")};
const dateOnly = value => /^\d{4}-\d{2}-\d{2}$/.test(value);
const dateValue = value => new Date(dateOnly(value) ? value+'T00:00:00' : value);

function normalizeItem(item) {
  const time = value => typeof value === 'string' && Number.isFinite(dateValue(value).valueOf()) &&
    (dateOnly(value) ? dayKey(dateValue(value)) === value : /(?:Z|[+-]\d{2}:\d{2})$/.test(value));
  if (!item || typeof item.id !== 'string' || !item.id || item.id.length > 128 ||
    typeof item.title !== 'string' || !item.title.trim() || item.title.length > 512 || !time(item.start) ||
    item.end !== undefined && (!time(item.end) || dateOnly(item.start) !== dateOnly(item.end) || dateValue(item.end) <= dateValue(item.start)) ||
    item.label !== undefined && (typeof item.label !== 'string' || item.label.length > 96)) throw Error('invalid_calendar_item');
  const {id,title,start,end,label} = item;
  return {id,title,start,end,label};
}

export function mountCalendar(root, {invoke:call, menu, mobile}) {
  const byPart = key => root.querySelector('[data-calendar-part="' + key + '"]');
  const schedule = byPart('schedule'), period = byPart('period');
  const lifetime = new AbortController(), hiddenSources = new Set();
  let language = 'en', readOnly = true, ready = false, revision = -1;
  let active = false, refreshNeeded = true;
  let mode = mobile ? 'day' : 'week', range, grid, dayDialog, filterDialog, chrome;
  let sourceList = [ownSource], entries = new Map(), generation = 0;
  const text = (key, parameters) => translate(language, key, parameters);
  const format = options => new Intl.DateTimeFormat(language === 'zh' ? 'zh-CN' : 'en', options);
  const clock = value => format({hour:'2-digit',minute:'2-digit',hourCycle:'h23'}).format(dateValue(value));
  const dateLabel = day => format({dateStyle:'full'}).format(day);
  const heading = () => {
    if (!range) return '';
    const first = grid?.date() ?? range.start;
    switch (mode) {
      case 'day': return format({month:'short',day:'numeric'}).format(first)+' · '+format({weekday:'short'}).format(first);
      case 'week': {
        const start = range.start, end = addDays(range.end,-1);
        const full = {year:'numeric',month:'short',day:'numeric'};
        if (language !== 'zh') return format(full).formatRange(start,end);
        const sameYear = start.getFullYear() === end.getFullYear();
        const sameMonth = sameYear && start.getMonth() === end.getMonth();
        const startLabel = format(mobile && sameYear ? {month:'long',day:'numeric'} : full).format(start);
        const endLabel = format(sameMonth ? {day:'numeric'} : sameYear ? {month:'long',day:'numeric'} : full).format(end);
        return startLabel+' – '+endLabel;
      }
      case 'month': return format({year:'numeric',month:'short'}).format(first);
      case 'year': return String(first.getFullYear());
    }
  };

  function fail(error, key, label) {
    if (lifetime.signal.aborted) return;
    const message = label ? text("calendar.unableToRead")+label
      : error?.code === 'conflict'
        ? text("calendar.thisItemChangedOpenItAgainToEdit")
        : text("calendar.theOperationCouldNotBeCompleted");
    notify(message,{tone:'error',duration:4200,key:'calendar-'+key});
  }

  async function open(key, input) {
    try { await call(key,input); }
    catch (error) { fail(error,key); }
  }

  function createEvent(day, minute) {
    const start = timeAt(day,minute);
    void open('open-event',{startAt:start.toISOString(),endAt:new Date(start.valueOf()+3600000).toISOString()});
  }

  function entryText(item) {
    const time = dateOnly(item.start) ? '' : clock(item.start)+(item.end ? '–'+clock(item.end) : '');
    return [item.label,time].filter(Boolean).join(' ');
  }

  function renderGrid() {
    if (!grid || lifetime.signal.aborted) return;
    const sources = new Map(sourceList.filter(source => !hiddenSources.has(source.key)).map(source => [source.key,source.name[language]]));
    const items = [];
    for (const [key, records] of entries) {
      if (!sources.has(key)) continue;
      for (const item of records) items.push({...item,source:key,sourceName:sources.get(key)});
    }
    grid.renderItems(items,mode,range);
  }

  function refreshFilters() {
    if (!filterDialog) return;
    const view = filterDialog.content;
    const active = document.activeElement?.dataset.sourceKey;
    view.replaceChildren(node('h3',null,text("calendar.sources")));
    for (const source of sourceList) {
      const label = node('label');
      label.dataset.rfUi = 'check-label';
      const checkbox = node('input');
      checkbox.type = 'checkbox';
      checkbox.dataset.sourceKey = source.key;
      checkbox.checked = !hiddenSources.has(source.key);
      checkbox.addEventListener('change',() => {
        if (checkbox.checked) hiddenSources.delete(source.key);
        else hiddenSources.add(source.key);
        renderGrid();
      });
      label.append(checkbox,node('span',null,source.name[language]));
      view.append(label);
    }
    if (active) view.querySelector('[data-source-key="'+CSS.escape(active)+'"]')?.focus({preventScroll:true});
  }

  function showFilters(trigger) {
    const content = node('section','calendar-dialog');
    filterDialog = {content,handle:openDialog(content,{
      position:mobile || root.clientWidth < 500 ? 'bottom' : 'anchor',anchor:trigger,returnFocus:trigger,
      label:text("calendar.calendarSources"),onClose:() => { filterDialog = undefined; },
    })};
    refreshFilters();
  }

  function showDateJump(trigger) {
    const label = node('label','calendar-jump');
    const input = node('input');
    input.type = 'date';
    input.value = dayKey(grid.date());
    label.append(node('span',null,text("calendar.goToDate")),input);
    const dialog = openDialog(label,{position:mobile || root.clientWidth < 500?'bottom':'anchor',anchor:trigger,returnFocus:trigger,
      initialFocus:input,label:text("calendar.goToDate")});
    input.addEventListener('change',() => {
      if (input.value) { grid.goto(dateValue(input.value)); void dialog.close(); }
    });
  }

  function showTools(trigger) {
    const content = node('section','calendar-dialog calendar-tools');
    let picked;
    const actions = [
      [text("calendar.previous"),'reeflat-chevron-left',() => grid.step(-1)],
      [text("calendar.next"),'reeflat-chevron-right',() => grid.step(1)],
      [text("calendar.goToDate"),'reeflat-calendar',() => showDateJump(trigger)],
      [text("calendar.sources"),'reeflat-filter',() => showFilters(trigger)],
    ];
    for (const [label,icon,run] of actions) {
      const control = button(label,() => { picked = run; void dialog.close(); });
      control.prepend(createIcon(icon,{size:16}));
      content.append(control);
    }
    const dialog = openDialog(content,{position:mobile?'bottom':'anchor',anchor:trigger,returnFocus:trigger,
      label:text("calendar.calendarTools"),onClose:() => picked?.()});
  }

  function buildChrome() {
    const today = button(text("calendar.today"),() => grid.goto(new Date()),null,'calendar-today');
    const prev = button(text("calendar.previous"),() => grid.step(-1),'reeflat-chevron-left','calendar-step');
    const next = button(text("calendar.next"),() => grid.step(1),'reeflat-chevron-right','calendar-step');
    const viewLabel = text("calendar.calendarView");
    const view = node('select','calendar-view-picker');
    const segments = node('div','calendar-view-segments');
    segments.dataset.rfUi = 'segmented';
    segments.setAttribute('role','group');
    segments.setAttribute('aria-label',viewLabel);
    view.setAttribute('aria-label',viewLabel);
    const changeView = key => {
      if (mode === key) return;
      mode = key;
      updateChrome();
      grid.view(modes[key][0]);
    };
    const viewButtons = new Map();
    for (const [key,[,message]] of Object.entries(modes)) {
      const label = text(message);
      const option = node('option',null,label);
      option.value = key;
      view.append(option);
      const control = button(label,() => changeView(key));
      segments.append(control);
      viewButtons.set(key,control);
    }
    view.addEventListener('change',() => changeView(view.value));
    const jump = button(text("calendar.goToDate"),event => showDateJump(event.currentTarget),'reeflat-calendar','calendar-secondary');
    const filter = button(text("calendar.sources"),event => showFilters(event.currentTarget),'reeflat-filter','calendar-secondary');
    const more = button(text("calendar.calendarTools"),event => showTools(event.currentTarget),'reeflat-more','calendar-more');
    for (const control of [jump,filter,more]) control.setAttribute('aria-haspopup','dialog');
    const add = button(text("calendar.newEvent"),() => createEvent(grid.date(),9*60),'reeflat-add','calendar-add');
    add.dataset.rfVariant = 'primary';
    add.append(node('span','calendar-add-label',text("calendar.newEvent")));
    byPart('navigation').replaceChildren(prev,today,next);
    byPart('views').replaceChildren(view,segments);
    byPart('actions').replaceChildren(jump,filter,more,add);
    return {language,view,viewButtons,add};
  }

  function updateChrome() {
    root.dataset.mode = mode;
    period.textContent = heading();
    period.title = period.textContent;
    if (chrome?.language !== language) chrome = buildChrome();
    chrome.view.value = mode;
    for (const [key,control] of chrome.viewButtons) control.setAttribute('aria-pressed',String(key === mode));
    chrome.add.disabled = readOnly || !ready;
  }

  const detailOptions = {
    clock,
    get readOnly() { return readOnly; },
    openEvent: appointment => void open('open-event',{eventId:appointment.eventId}),
    eventMenu(appointment, click) {
      menu({x:click.clientX,y:click.clientY,label:text("calendar.eventActions"),
        returnFocus:click.currentTarget,anchor:click.currentTarget,
        actions:[{key:'delete-event',label:text("calendar.deleteEvent"),
          run:() => void open('confirm-delete',{eventId:appointment.eventId})}]});
    },
  };

  async function pages(key, input, current, project) {
    const items = [], seen = new Set();
    let cursor = null;
    do {
      if (!current()) return null;
      const page = await call(key,input(cursor));
      if (!current()) return null;
      if (!Array.isArray(page?.items) || page.nextCursor !== null &&
        (typeof page.nextCursor !== 'string' || !page.nextCursor || page.nextCursor.length>4096 || seen.has(page.nextCursor) || seen.size>=256)) {
        throw Error('invalid_calendar_page');
      }
      items.push(...page.items.map(project));
      cursor = page.nextCursor;
      if (cursor) seen.add(cursor);
    } while (cursor);
    return items;
  }

  function read(source, span, current, summary = false) {
    const payload = {from:span.start.toISOString(),until:span.end.toISOString()};
    const continuation = cursor => cursor ? {cursor} : {};
    if (source.key === ownSource.key) {
      return pages('events',cursor => ({...payload,...continuation(cursor)}),current,
        own => ({...normalizeItem({id:own.eventId,start:own.startAt,end:own.endAt,title:own.title}),own}));
    }
    return pages('source-items',cursor => ({provider:source.key,range:{...payload,fromDay:dayKey(span.start),untilDay:dayKey(span.end),
      locale:language,...(summary ? {summary} : {}),...continuation(cursor)}}),current,normalizeItem);
  }

  function renderDay(view) {
    if (view !== dayDialog) return;
    const content = view.content;
    content.replaceChildren(node('h3',null,dateLabel(view.day)));
    let hasRows = false;
    for (const source of sourceList) {
      if (hiddenSources.has(source.key)) continue;
      const records = view.items.get(source.key);
      const failed = view.failed.has(source.key);
      if (!records?.length && !failed) continue;
      hasRows = true;
      const group = node('section','calendar-source-group');
      group.append(node('h4',null,source.name[language]+(records?.length ? ' · '+records.length : '')));
      for (const item of [...(records??[])].sort((a,b) => dateValue(a.start)-dateValue(b.start) || a.title.localeCompare(b.title,language))) {
        if (item.own) group.append(eventCard(item.own,text,detailOptions));
        else {
          const row = node('div','calendar-day-item');
          const timestamp = entryText(item);
          if (timestamp) row.append(node('small',null,timestamp));
          row.append(node('span',null,item.title));
          group.append(row);
        }
      }
      if (failed) {
        const retry = button(text("calendar.retry"),() => updateDay(view));
        retry.dataset.rfVariant = 'text';
        group.append(retry);
      }
      content.append(group);
    }
    if (view.loading || !hasRows) {
      const status = node('p','calendar-empty',view.loading ? text("calendar.loading") : text("calendar.noItems"));
      status.setAttribute('role','status');
      content.append(status);
    }
  }

  function updateDay(view) {
    const token = ++view.token;
    const current = () => view === dayDialog && token === view.token && !lifetime.signal.aborted;
    view.failed.clear();
    view.loading = true;
    renderDay(view);
    const span = {start:view.day,end:addDays(view.day,1)};
    const sources = sourceList.filter(source => !hiddenSources.has(source.key));
    void Promise.all(sources.map(async source => {
      try {
        const result = await read(source,span,current);
        if (result && current()) view.items.set(source.key,result);
      } catch (error) {
        if (!current()) return;
        if (['forbidden','provider_unavailable'].includes(error?.code)) view.items.delete(source.key);
        view.failed.add(source.key);
        fail(error,source.key,source.name[language]);
      }
      if (current()) renderDay(view);
    })).then(() => {
      if (current()) { view.loading = false; renderDay(view); }
    });
  }

  function showDay(date, trigger) {
    const day = addDays(date,0);
    const content = node('section','calendar-dialog');
    const view = {day,content,token:0,items:new Map(),failed:new Set()};
    const handle = openDialog(content,{position:mobile || root.clientWidth < 500?'bottom':'center',width:mobile?undefined:520,
      label:dateLabel(day),returnFocus:trigger,onClose:() => { dayDialog = undefined; }});
    dayDialog = {...view,handle};
    updateDay(dayDialog);
  }

  const refresh = createRefreshQueue(async signal => {
    if (!ready || !active || !range) return true;
    const token = generation, span = range;
    const current = () => !signal.aborted && ready && active && token === generation;
    const own = load(ownSource);
    let available = [];
    try {
      available = await pages('sources',after => after ? {after} : {},current,source => source);
    } catch (error) {
      if (current()) fail(error,'sources',text("calendar.calendarSources2"));
    }
    if (!current()) return true;
    sourceList = [ownSource,...(available??[])];
    const admitted = new Set(sourceList.map(source => source.key));
    for (const key of entries.keys()) if (!admitted.has(key)) entries.delete(key);
    renderGrid();
    refreshFilters();
    if (dayDialog) updateDay(dayDialog);
    await Promise.all([own,...sourceList.slice(1).map(load)]);
    if (current()) refreshNeeded = false;

    async function load(source) {
      try {
        const result = await read(source,span,current,mode==='year');
        if (result && current()) entries.set(source.key,result);
      } catch (error) {
        if (!current()) return;
        if (['forbidden','provider_unavailable'].includes(error?.code)) entries.delete(source.key);
        fail(error,source.key,source.name[language]);
      }
      if (current()) renderGrid();
    }
  });

  grid = mountGrid(schedule,{
    mode:modes[mode][0],
    dateLabel, entryText, showDay,
    changed(span) {
      if (range?.start.valueOf() === span.start.valueOf() && range.end.valueOf() === span.end.valueOf() && range.view === span.view) return;
      range = span;
      generation++;
      entries = new Map();
      period.textContent = heading();
      period.title = period.textContent;
      renderGrid();
      refreshNeeded = true;
      if (ready && active) refresh.invalidate();
    },
    moreText: count => '+'+count,
  });

  function update(state) {
    const availabilityChanged = ready !== state.available;
    const changed = revision !== state.contentRevision || availabilityChanged || language !== state.language;
    const presentation = availabilityChanged || language !== state.language || readOnly !== state.readOnly;
    if (changed || active !== state.active) generation++;
    refreshNeeded ||= changed;
    active = state.active;
    ready = state.available;
    language = state.language;
    readOnly = state.readOnly;
    revision = state.contentRevision;
    if (presentation) { grid.locale(language); updateChrome(); }
    if (ready && active && refreshNeeded) refresh.invalidate();
  }

  updateChrome();
  return {update, close() {
    lifetime.abort();
    refresh.close();
    void dayDialog?.handle.close();
    void filterDialog?.handle.close();
    grid.close();
  }};
}
