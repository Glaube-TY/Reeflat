import {cleanup,effect,lifecycle,signal} from "nsh";
import {SummaryList} from "../../../../apps/ui/SummaryList";
import type {ViewProps} from "../../../../apps/ui/PluginView";
import {decodeTaskWindow} from "../client";
import {collectionWindow,localDay} from "../collections";
import {labels} from "../Controls";

export function todayTime(due:Date,zh:boolean){
 const hour=due.getHours();
 return (zh?hour:hour%12||12)+":"+String(due.getMinutes()).padStart(2,"0")+(zh?"":hour<12?" AM":" PM");
}
export function TodayTasks(p:ViewProps){
 const t=labels(p.locale==="zh"),day=signal(localDay()),visible=()=>!!p.visible&&p.available&&(p.surface().mount==="desktop"||lifecycle()==="active");
 effect(()=>{
  if(!visible())return;
  let timer:ReturnType<typeof setTimeout>;
  function refresh(){
   const now=new Date(),tomorrow=new Date(now.getFullYear(),now.getMonth(),now.getDate()+1);
   day.set(localDay(now));
   timer=setTimeout(refresh,tomorrow.getTime()-now.getTime()+20);
  }
  refresh();cleanup(()=>clearTimeout(timer));
 });
 async function load(){
  const now=new Date(),today=localDay(now);
  const {items}=decodeTaskWindow(await p.session.operation("query",{collection:"today",...collectionWindow("today",now),sort:"due",limit:5,window:true}));
  return {items:items.map(row=>{
   const due=row.dueAt?new Date(row.dueAt):undefined,overdue=due&&localDay(due)<today;
   return {id:row.taskId,title:row.title,due:overdue?"overdue" as const:undefined,detail:due?(overdue?t("overdue2"):todayTime(due,p.locale==="zh")):undefined};
  })};
 }
 return <SummaryList host={p} locale={p.locale} visible={visible()} title={t("tasksToday")} icon="reeflat-tasks" mobile={p.surface().mount==="mobileBento"} openPrimary={p.openPrimary}
  scope={String(day())} version={String(p.contentRevision)} empty={t("noTasksToday")} load={load} onOpen={async id=>{await p.session.openDetail("main","open-task",{id});}}/>;
}
