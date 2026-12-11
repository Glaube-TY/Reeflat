import {Calendar} from '@fullcalendar/core';
import zhCN from '@fullcalendar/core/locales/zh-cn';
import interaction from '@fullcalendar/interaction';
import timeGrid from '@fullcalendar/timegrid';
import dayGrid from '@fullcalendar/daygrid';
import multiMonth from '@fullcalendar/multimonth';
import {addDays,dayKey} from './dates.js';
import {node} from './layout.js';

function firstDate(value) {
  return addDays(new Date(value.length===10 ? value+'T00:00:00' : value),0);
}

function yearCounts(items,range) {
  const counts = new Map();
  for (const item of items) {
    const first = firstDate(item.start);
    const until = item.end ? new Date(item.end.length===10 ? item.end+'T00:00:00' : item.end) : addDays(first,1);
    for (let day = first < range.start ? range.start : first; day < range.end && day < until; day = addDays(day,1)) {
      const key = dayKey(day);
      counts.set(key,(counts.get(key) ?? 0)+1);
    }
  }
  return [...counts].map(([day,count]) => ({
    id:day, start:day, allDay:true, title:String(count), extendedProps:{count},
  }));
}

export function mountGrid(container, api) {
  const grid = node('div','calendar-grid');
  container.replaceChildren(grid);
  const ink = document.createElement('canvas').getContext('2d');
  const alignToday = () => {
    const glyph = grid.querySelector('.calendar-day-glyph');
    if (!glyph || !ink) return;
    const style = getComputedStyle(glyph);
    ink.font = `${style.fontStyle} ${style.fontWeight} ${style.fontSize} ${style.fontFamily}`;
    ink.fontKerning = style.fontKerning;
    ink.letterSpacing = style.letterSpacing === 'normal' ? '0px' : style.letterSpacing;
    ink.textAlign = 'center';
    const {actualBoundingBoxLeft:left, actualBoundingBoxRight:right} = ink.measureText(glyph.textContent);
    glyph.style.translate = `${(left - right) / 2}px`;
  };

  let contentKey, locale, allDay = false;
  const calendar = new Calendar(grid,{
    plugins:[timeGrid,dayGrid,multiMonth,interaction],locales:[zhCN],initialView:api.mode,firstDay:1,
    headerToolbar:false,height:'100%',handleWindowResize:false,allDaySlot:false,nowIndicator:true,
    showNonCurrentDates:false,fixedWeekCount:false,dayMaxEvents:2,multiMonthMaxColumns:3,multiMonthMinWidth:265,
    navLinks:true,editable:false,eventInteractive:true,displayEventTime:false,timeZone:'local',
    navLinkDayClick:(date,event) => api.showDay(date,event.target.closest('a') ?? event.target),
    datesSet({view}) { api.changed({start:view.currentStart,end:view.currentEnd,view:view.type}); },
    dayHeaderFormat:{weekday:'short'},
    dayHeaderContent({text:weekday,date,isToday,view}) {
      if (!view.type.startsWith('timeGrid')) return {domNodes:[node('span',null,weekday)]};
      const number = node('span','calendar-day-number');
      number.append(node('span',isToday?'calendar-day-glyph':null,String(date.getDate())));
      if (isToday) {
        number.setAttribute('aria-current','date');
        queueMicrotask(alignToday);
      }
      return {domNodes:[node('span','calendar-weekday',weekday),number]};
    },
    slotLabelFormat:{hour:'2-digit',minute:'2-digit',hour12:false},
    slotDuration:'00:30:00',slotLabelInterval:'01:00:00',
    scrollTime:'07:00:00',scrollTimeReset:false,slotEventOverlap:false,
    defaultTimedEventDuration:'00:30:00',eventMinHeight:27,
    dateClick:info => api.showDay(info.date,info.dayEl),
    moreLinkContent:({num}) => api.moreText(num),
    moreLinkClick(info) {
      api.showDay(info.date,info.jsEvent.currentTarget);
      return true; // The shared dialog handled the overflow link.
    },
    eventClick(info) {
      const box = info.jsEvent.target.closest('td[data-date]');
      const day = box ? firstDate(box.dataset.date) : info.event.start;
      if (day) api.showDay(day,info.el);
    },
    eventContent({event}) {
      const {item,count} = event.extendedProps;
      if (count) return {domNodes:[node('span','calendar-count',String(count))]};
      const card = node('span','calendar-grid-entry');
      const time = api.entryText(item);
      card.title = [item.sourceName,time,item.title].filter(Boolean).join(' · ');
      card.append(node('span','calendar-item-name',item.title),node('small','calendar-item-source',[item.sourceName,event.allDay?'':time].filter(Boolean).join(' · ')));
      return {domNodes:[card]};
    },
  });

  let frame, width, height;
  const observer = new ResizeObserver(() => {
    const nextWidth = container.clientWidth, nextHeight = container.clientHeight;
    if (width === nextWidth && height === nextHeight) return;
    width = nextWidth;
    height = nextHeight;
    if (!width || !height || frame !== undefined) return;
    frame = requestAnimationFrame(() => {
      frame = undefined;
      if (!container.clientWidth || !container.clientHeight) return;
      calendar.updateSize();
      alignToday();
    });
  });
  observer.observe(container);
  window.addEventListener('reeflat-appearance',alignToday);
  document.fonts.addEventListener('loadingdone',alignToday);
  calendar.render();
  return {
    date:() => calendar.getDate(),
    goto:date => calendar.gotoDate(date),
    step:direction => direction < 0 ? calendar.prev() : calendar.next(),
    view:type => calendar.changeView(type,calendar.getDate()),
    locale(language) {
      const next = language === 'zh' ? 'zh-cn' : 'en';
      if (locale !== next) calendar.setOption('locale',next);
      locale = next;
    },
    renderItems(items,mode,range) {
      if (!range) return;
      const records = mode === 'year' ? yearCounts(items,range) : items.map(item => ({
        id:item.source+'/'+item.id,title:item.title,start:item.start,end:item.end,allDay:item.start.length===10,
        extendedProps:{item},
      }));
      const nextAllDay = ['day','week'].includes(mode) && records.some(item => item.allDay);
      const nextKey = JSON.stringify(records);
      if (contentKey === nextKey && allDay === nextAllDay) return;
      calendar.batchRendering(() => {
        if (allDay !== nextAllDay) calendar.setOption('allDaySlot',nextAllDay);
        if (contentKey !== nextKey) calendar.setOption('events',records);
        allDay = nextAllDay;
        contentKey = nextKey;
      });
    },
    close() {
      if (frame !== undefined) cancelAnimationFrame(frame);
      observer.disconnect();
      window.removeEventListener('reeflat-appearance',alignToday);
      document.fonts.removeEventListener('loadingdone',alignToday);
      calendar.destroy();
    },
  };
}
