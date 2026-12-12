import {translate} from '../../i18n/messages.mts';
import {useCallback,useEffect,useState} from 'react';
import {SummaryList,type SummaryItem,type SummaryViewProps} from '../../../../packages/ui/src/summary-react';
import {decodeTaskPage} from '../client';
import {collectionWindow,localDay} from '../collections';

export default function TodayTasks(props:SummaryViewProps){
 const {invoke,locale,visible,available,openDetail}=props,zh=locale==='zh';
 const [,setDay]=useState(localDay);
 const day=localDay();
 useEffect(()=>{
  if(!visible||!available)return;
  let timer:number;
  const refresh=()=>{
   clearTimeout(timer);
   if(document.hidden)return;
   const now=new Date(),tomorrow=new Date(now.getFullYear(),now.getMonth(),now.getDate()+1);
   setDay(localDay(now));
   timer=window.setTimeout(refresh,tomorrow.getTime()-now.getTime()+20);
  };
  refresh();
  document.addEventListener('visibilitychange',refresh);
  return()=>{clearTimeout(timer);document.removeEventListener('visibilitychange',refresh);};
 },[visible,available]);
 const load=useCallback(async()=>{
  const now=new Date();
  const {items}=decodeTaskPage(await invoke('query',{collection:'today',...collectionWindow('today',now),sort:'due',limit:5}));
  const time=new Intl.DateTimeFormat(locale==='zh'?'zh-CN':'en',{hour:'numeric',minute:'2-digit'});
  const today=localDay(now);
  return items.map((row):SummaryItem=>{
   const dueAt=row.dueAt?new Date(row.dueAt):undefined;
   const overdue=dueAt&&localDay(dueAt)<today;
   return {id:row.taskId,title:row.title,due:overdue?'overdue':undefined,
    detail:dueAt?(overdue?translate(zh, "tasks.overdue2"):time.format(dueAt)):undefined};
  });
 },[invoke,locale]);
 return <SummaryList {...props} version={props.version+'/'+day} title={translate(zh, "tasks.tasksToday")}
  empty={translate(zh, "tasks.noTasksToday")} load={load} onOpen={id=>openDetail('main','open-task',{id})}/>;
}
