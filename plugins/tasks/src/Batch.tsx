import {View,Text,signal} from "nsh";
import {Button} from "../../../apps/ui/ShellControls";
import {appearanceTokens as theme} from "../../../apps/ui/native-appearance";
import {translate} from "../i18n/messages.mts";
import {localDay,fromLocalInput} from "./collections";
import type {TaskRow,taskValues} from "./client";
import {Action,Caption,Field,Choice,muted,popup,type TaskContext} from "./Controls";
import {organizations} from "./Organization";

export type Selection={checked:Set<string>;rangeStart:string};
export const resetSelection=():Selection=>({checked:new Set(),rangeStart:""});
export function selectRange(old:Selection,items:Pick<TaskRow,"taskId"|"seriesId">[],id:string,range:boolean):Selection{
 const eligible=(key:string)=>items.findIndex(row=>row.taskId===key&&!row.seriesId);
 const start=eligible(old.rangeStart),end=eligible(id),checked=new Set([...old.checked].filter(key=>eligible(key)>=0));
 if(end<0)return {checked,rangeStart:start<0?"":old.rangeStart};
 if(range&&start>=0){
  for(const row of items.slice(Math.min(start,end),Math.max(start,end)+1))if(!row.seriesId&&checked.size<8)checked.add(row.taskId);
 }else if(range||!checked.has(id)){if(checked.size<8)checked.add(id);}else checked.delete(id);
 return {checked,rangeStart:id};
}
type Patch=Partial<ReturnType<typeof taskValues>>;
export function deadlineDraft(scope:()=>string,apply:(values:Patch)=>Promise<boolean>){
 const source=scope(),value=signal(""),busy=signal(false),invalid=signal(false);
 return {value,busy,invalid,change(next:string){value.set(next);invalid.set(false);},async confirm(){
  if(busy()||source!==scope()||!value())return false;
  busy.set(true);
  try{return await apply({dueAt:fromLocalInput(value())});}catch{invalid.set(true);return false;}finally{busy.set(false);}
 }};
}
export function BatchTools(p:{ctx:TaskContext;rows:TaskRow[];trash:boolean;apply:(values:Patch,action?:string)=>Promise<boolean>;exit:()=>void}){
 const c=p.ctx,t=c.t,locked=()=>c.locked||!p.rows.length;
 function edit(close:()=>Promise<boolean>){
  const projects=organizations(c,"project"),tags=organizations(c,"tag"),scope=()=>p.rows.map(row=>row.taskId).join("/");
  const initial=scope(),due=deadlineDraft(scope,p.apply);
  const save=async(patch:Patch)=>{if(initial===scope()&&await p.apply(patch))await close();};
  const choice=(key:string,items:[string,string][],change:(value:string)=>unknown)=><><Caption label={t(key)}/><Choice ctx={c} label={t(key)} items={items} disabled={locked()} value="" change={value=>value&&change(value)}/></>;
  return <>
   {choice("moveToList",[["",t("chooseList")],["none",t("inbox")],...projects.options()],value=>save({projectId:value==="none"?null:value,sectionId:null}))}{projects.more()}
   {choice("priority",["choosePriority","none","high","medium","low"].map((key,i)=>[i?key:"",t(key)]),value=>save({priorityKey:value==="none"?null:value}))}
   <Caption label={t("deadline")}/><Field ctx={c} label={t("deadline")} value={due.value()} change={due.change} placeholder="YYYY-MM-DDTHH:mm" disabled={locked()||due.busy()}/>
   {due.invalid()&&<Text role="alert" style={{color:muted()}}>{t("checkTheValuesDateRangeAndTaskHierarchy")}</Text>}
   <View class="flex-row" style={{gap:8}}><Button height={c.touch?44:32} label={c.locale==="zh"?"取消":"Cancel"} press={close}/><Button height={c.touch?44:32} variant="primary" label={c.locale==="zh"?"确认":"Confirm"} disabled={!due.value()||locked()||due.busy()} press={async()=>{if(await due.confirm())await close();}}/></View>
   <Action ctx={c} label={t("clearDeadline")} disabled={locked()} press={()=>save({dueAt:null})}/>
   {choice("setTag",[["",t("chooseTag")],["none",t("clearTags")],...tags.options()],value=>save({tagIds:JSON.stringify(value==="none"?[]:[value])}))}{tags.more()}
   <Action ctx={c} label={t("someday")} disabled={locked()} press={()=>save({someday:true,planDay:null})}/>
   <Action ctx={c} label={t("markIncomplete")} disabled={locked()} press={()=>save({statusKey:"open"})}/>
  </>;
 }
 return <View class="flex-row flex-wrap items-center" accessibilityLabel={t("batchActions")} style={{paddingHorizontal:c.compact?8:16,paddingVertical:8,gap:6,backgroundColor:theme()["surface-muted"],borderTopWidth:1,borderBottomWidth:1,borderColor:theme()["border-soft"]}}>
  <Text style={{color:muted()}}>{translate(c.locale==="zh","tasks.8Selected",[p.rows.length])}</Text>
  {p.trash?<Action ctx={c} label={t("restore")} icon="reeflat-undo" disabled={locked()} press={()=>p.apply({},"restore")}/>:<>
   <Action ctx={c} label={t("complete")} icon="reeflat-check" disabled={locked()} press={()=>p.apply({statusKey:"completed"})}/>
   <Action ctx={c} label={t("today")} disabled={locked()} press={()=>p.apply({planDay:localDay(),someday:false,deferUntil:null})}/>
   <Action ctx={c} outlined label={t("edit")} icon="reeflat-settings" disabled={locked()} press={node=>popup(c,node,t("batchEdit"),edit,480,undefined,"center")}/>
   <Action ctx={c} label={t("trash")} icon="reeflat-delete" disabled={locked()} press={()=>p.apply({},"delete")}/>
  </>}
  <Action ctx={c} label={t("exitSelection")} only icon="reeflat-close" press={p.exit}/>
 </View>;
}
