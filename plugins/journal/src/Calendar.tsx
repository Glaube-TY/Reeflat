import {createContext, useContext, useRef, useState} from 'react';
import {Day, DayPicker, type DayProps} from 'react-day-picker';
import {enUS, zhCN} from 'react-day-picker/locale';
import {DialogTrigger, type DialogControl} from '../../../sdk/plugin/dialog-react';
import {Icon} from '../../../sdk/plugin/icons-react.js';
import {calendarDate, dayNumber, isDay, maxDay, minDay} from './dates.js';
import {type Entry, type Translate} from './client';
import {dominantMood, MoodDot} from './MoodPicker';
import {entryPreview} from './EntryPreview';
import 'react-day-picker/style.css';

const firstMonth = calendarDate(minDay);
const lastMonth = calendarDate(maxDay);
const calendarMonths = Array.from({length: 12}, (_, index) => index + 1);

export const monthStart = (day: number) => Math.floor(day / 100) * 100 + 1;

export function monthEnd(month: number) {
 const date = calendarDate(month);
 date.setMonth(date.getMonth() + 1, 0);
 return dayNumber(date);
}

export function moveMonth(day: number, offset: number) {
 const date = calendarDate(monthStart(day));
 date.setMonth(date.getMonth() + offset);
 const month = dayNumber(date);
 return isDay(month) ? month + Math.min(day % 100, monthEnd(month) % 100) - 1 : null;
}

export function moveDay(day: number, offset: number) {
 const date = calendarDate(day);
 date.setDate(date.getDate() + offset);
 const target = dayNumber(date);
 return isDay(target) ? target : null;
}

export function dayLabel(day: number, locale: 'zh' | 'en') {
 return new Intl.DateTimeFormat(locale, {weekday: 'long', year: 'numeric', month: 'long', day: 'numeric'}).format(calendarDate(day));
}

type CalendarOverview = {openEntry: (entry: Entry) => void; writeEntry?: (day: number) => void};
const CalendarEntries = createContext<{
 rows: ReadonlyMap<number, Entry[]>; overview?: CalendarOverview; t: Translate; locale: 'zh' | 'en';
} | null>(null);

function JournalDay(props: DayProps) {
 const {rows, overview, locale, t} = useContext(CalendarEntries)!;
 const date = dayNumber(props.day.date);
 const entries = rows.get(date);
 const mood = !overview && entries?.length ? dominantMood(entries) : null;
 return <Day {...props} data-mood={mood ?? undefined}>
  {props.children}
  {overview && !props.modifiers.outside && (entries?.length ? <>
   <span className="journal-calendar-dots" aria-hidden="true">
    {[...new Set(entries.map(entry => entry.mood))].slice(0, 3).map(mood => <MoodDot key={mood ?? 'recorded'} mood={mood}/>)}
   </span>
   <span className="journal-calendar-previews">
    {entries.slice(0, 2).map(entry => {
     const preview = entryPreview(entry.body);
     return <button key={entry.entryId} type="button" data-rf-variant="ghost" onClick={() => overview.openEntry(entry)}>
      <MoodDot mood={entry.mood}/><span>{preview.text.split('\n', 1)[0] || (preview.images.length || preview.attachments ? t("journal.attachment") : t("journal.journalEntry"))}</span>
     </button>;
    })}
    {entries.length > 2 && <span className="journal-calendar-extra" aria-label={t("journal.moreEntries", [(entries.length - 2)])}>+{entries.length - 2}</span>}
   </span>
  </> : overview.writeEntry && <button type="button" className="journal-calendar-add" data-rf-variant="ghost"
   aria-label={t("journal.writeOnDate", [dayLabel(date, locale)])} onClick={() => overview.writeEntry?.(date)}><Icon name="reeflat-add" size={14}/></button>)}
 </Day>;
}

const calendarComponents = {Day: JournalDay, MonthCaption: () => <></>};

function MonthJump({month, locale, onSelect, t}: {
 month: number; locale: 'zh' | 'en'; onSelect: (month: number) => void; t: Translate;
}) {
 const [year, setYear] = useState(String(Math.floor(month / 10000)));
 const validYear = /^[0-9]{1,4}$/.test(year) && Number(year) > 0;
 const monthFormat = new Intl.DateTimeFormat(locale, {month: 'short'});
 return <div className="journal-form journal-month-jump">
  <label>{t("journal.year")}<input type="number" min="1" max="9999" inputMode="numeric" value={year} onChange={event => setYear(event.target.value)}/></label>
  <div className="journal-month-choices" role="group" aria-label={t("journal.month")}>
   {calendarMonths.map(monthNumber => {
    const target = Number(year) * 10000 + monthNumber * 100 + 1;
    return <button key={monthNumber} type="button" data-rf-variant="ghost" aria-pressed={target === month}
     disabled={!validYear} onClick={() => onSelect(target)}>{monthFormat.format(calendarDate(20000001 + monthNumber * 100))}</button>;
   })}
  </div>
 </div>;
}

export function JournalCalendar({month, day, today, locale, t, rows, overview, onMonth, onDay}: {
 month: number; day: number; today: number; locale: 'zh' | 'en'; t: Translate; rows: ReadonlyMap<number, Entry[]>;
 overview?: CalendarOverview; onMonth: (month: number) => void; onDay: (day: number) => void;
}) {
 const monthDialog = useRef<DialogControl>(null);
 const previous = moveMonth(month, -1);
 const next = moveMonth(month, 1);
 const title = new Intl.DateTimeFormat(locale, {year: 'numeric', month: 'long'}).format(calendarDate(month));
 const weekday = new Intl.DateTimeFormat(locale, {weekday: 'short'});
 return <section className="journal-calendar" data-overview={!!overview} aria-label={title}>
  <div className="journal-calendar-heading">
   <DialogTrigger control={monthDialog} label={t("journal.chooseYearAndMonth")} variant="ghost"
    options={{position: 'anchor', width: 264}} content={() => <MonthJump month={month} locale={locale} t={t} onSelect={value => {
     monthDialog.current?.close();
     onMonth(value);
    }}/>}>
    <span>{title}</span><Icon name="reeflat-chevron-down" size={14}/>
   </DialogTrigger>
   <div className="journal-date-navigation">
    <button type="button" data-rf-variant="ghost" data-rf-size="icon" aria-label={t("journal.previousMonth")} title={t("journal.previousMonth")}
     disabled={previous === null} onClick={() => previous !== null && onMonth(previous)}><Icon name="reeflat-chevron-left" size={16}/></button>
    <button type="button" data-rf-variant="ghost" data-rf-size="icon" aria-label={t("journal.nextMonth")} title={t("journal.nextMonth")}
     disabled={next === null} onClick={() => next !== null && onMonth(next)}><Icon name="reeflat-chevron-right" size={16}/></button>
   </div>
  </div>
  <CalendarEntries.Provider value={{rows, overview, t, locale}}>
   <DayPicker mode="single" required month={calendarDate(month)} onMonthChange={value => onMonth(dayNumber(value))}
    startMonth={firstMonth} endMonth={lastMonth} today={calendarDate(today)} locale={locale === 'zh' ? zhCN : enUS}
    weekStartsOn={1} fixedWeeks={!overview} hideNavigation selected={calendarDate(day)} onSelect={value => value && onDay(dayNumber(value))}
    modifiers={{recorded: value => rows.has(dayNumber(value))}} modifiersClassNames={{recorded: 'rdp-recorded'}} components={calendarComponents}
    formatters={{formatWeekdayName: date => weekday.format(date)}}
    labels={{labelGrid: () => title, labelDayButton: (date, modifiers) =>
     dayLabel(dayNumber(date), locale) + (modifiers.today ? t("journal.today") : '') + (modifiers.recorded ? t("journal.hasEntries") : '')}}/>
  </CalendarEntries.Provider>
 </section>;
}
