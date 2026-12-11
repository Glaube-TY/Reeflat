import {useLayoutEffect,useRef} from 'react';
import type {Invoke} from '@reeflat/contracts';
import {useContextMenu} from '../../../../sdk/plugin/menu-react';
import {mountCalendar} from '../calendar.js';
import '../../style.css';

interface CalendarProps {
  invoke:Invoke;
  locale:'zh'|'en';
  available:boolean;
  active?:boolean;
  readOnly:boolean;
  contentRevision:number;
  mobile:boolean;
}

export default function CalendarView({invoke,locale,available,active=true,readOnly,contentRevision,mobile}:CalendarProps) {
  const root=useRef<HTMLElement>(null),calendar=useRef<ReturnType<typeof mountCalendar> | null>(null);
  const menu=useContextMenu(),menuRef=useRef(menu);
  menuRef.current=menu;
  useLayoutEffect(()=>{
    const mounted=mountCalendar(root.current!,{invoke,mobile,menu:state=>menuRef.current(state)});
    calendar.current=mounted;
    return ()=>{calendar.current=null;mounted.close();};
  },[invoke,mobile]);
  useLayoutEffect(()=>calendar.current?.update({language:locale,available,active,readOnly,contentRevision}),[invoke,mobile,locale,available,active,readOnly,contentRevision]);

  return <section ref={root} className="calendar">
    <header className="calendar-toolbar">
      <h1 data-calendar-part="period"/>
      <div className="calendar-controls" data-rf-ui="toolbar">
        <div className="calendar-navigation" data-calendar-part="navigation"/>
        <div className="calendar-views" data-calendar-part="views"/>
        <div className="calendar-actions" data-calendar-part="actions"/>
      </div>
    </header>
    <div className="calendar-scroll" data-calendar-part="schedule" data-rf-horizontal-gestures="" tabIndex={0}/>
  </section>;
}
