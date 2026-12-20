import {View,Text,signal} from "nsh";
import {appearanceTokens as theme} from "../../../apps/ui/native-appearance";
import {Action,Choice,Caption,Field,muted,type TaskContext} from "./Controls";
import {organizations,manage} from "./Organization";
import {localDay,type TaskQuery} from "./collections";
import type {Item} from "../../../apps/ui/ShellControls";

export type TaskFilters=Pick<TaskQuery,"status"|"priority"|"sort"|"descending"|"projectId"|"sectionId"|"tagId"|"dueFrom"|"dueUntil">;
export const sorts=["created","manual","title","due","priority","completed"] as const;
export const sortLabels=["created","manual","title","deadline","priority","completed2"];
export function Filters(p:{ctx:TaskContext;current:TaskFilters;query:TaskQuery;apply:(next:TaskFilters)=>Promise<void>;actions:Item[];close:()=>Promise<boolean>}){
 const c=p.ctx,t=c.t,expanded=signal(""),name=signal(""),error=signal(false);
 const projects=organizations(c,"project"),sections=organizations(c,"section",()=>p.current.projectId??undefined),tags=organizations(c,"tag");
 const all=t("all"),descending=()=>p.current.descending??["created","completed"].includes(p.current.sort??"created");
 function set(key:keyof TaskFilters,value:unknown){
  const next={...p.current,[key]:value};
  if(value===undefined)delete next[key];
  if(key==="projectId")delete next.sectionId;
  return p.apply(next);
 }
 const group=(key:string,icon:string)=><View style={{borderTopWidth:1,borderColor:theme()["border-soft"]}}><Action ctx={c} label={t(key)} icon={icon} expanded={expanded()===key} press={()=>expanded.set(expanded()===key?"":key)}/></View>;
 const choose=(key:keyof TaskFilters,label:string,items:[string,string][])=>{
  const value=()=>p.current[key];
  return <Choice ctx={c} initial={!c.compact&&key==="status"} label={t(label)} items={[["",all],...items]} value={value()===null?"none":String(value()??"")} change={value=>set(key,value==="none"?null:value||undefined)}/>;
 };
 function dateField(key:"dueFrom"|"dueUntil",label:string){
  const until=key==="dueUntil",value=p.current[key],draft=signal(value?localDay(new Date(Date.parse(value)-(until?1:0))):"");
  function change(value:string){
   draft.set(value);
   if(!value){void set(key,undefined);return;}
   const date=new Date(value+"T00:00:00");
   if(!Number.isFinite(+date)||localDay(date)!==value)return;
   if(until)date.setDate(date.getDate()+1);
   void set(key,date.toISOString());
  }
  return <><Caption label={t(label)} icon="reeflat-calendar"/><Field ctx={c} label={t(label)} placeholder={t("anyDate")} value={draft()} change={change}/></>;
 }
 async function save(){
  if(!name().trim()||c.locked)return;
  const query={...p.query};delete query.cursor;delete query.viewId;
  try{await c.run(()=>c.api.writeOrganization("saved-view",null,{name:name().trim(),sortKey:Date.now(),query:JSON.stringify(query)}));name.set("");error.set(false);}catch{error.set(true);}
 }
 return <View style={{gap:8}}>
  <View class="flex-row items-center justify-between"><Text style={{fontWeight:600,color:theme().text,fontSize:18}}>{t(c.compact?"listSettings":"filterAndSort")}</Text>{!!Object.keys(p.current).length&&<Action ctx={c} label={t("clearFilters")} press={()=>p.apply({})}/>}</View>
  {(["status","priority","sort"] as const).map((key,index)=><View class="flex-row items-center" style={{gap:8}}>
   <View style={{flex:1}}><Caption label={t(key)} icon={["reeflat-square-check","reeflat-flag","reeflat-list-ordered"][index]}/></View>
   <View class="flex-row items-center" style={{flex:2,gap:6}}>
    <View style={{flex:1}}>{key==="sort"?<Choice ctx={c} label={t("taskSort")} items={sorts.map((key,i)=>[key,t(sortLabels[i])])} value={p.current.sort??"created"} change={value=>set("sort",value)}/>:choose(key,key,(key==="status"?["open","completed","skipped"]:["none","high","medium","low"]).map(value=>[value,t(value)]))}</View>
    {key==="sort"&&<Action ctx={c} only label={t(descending()?"descendingSwitchToAscending":"ascendingSwitchToDescending")} icon="reeflat-arrow-up-wide-narrow" press={()=>set("descending",!descending())}/>}
   </View>
  </View>)}
  {group("listsTagsAndDeadlines","reeflat-list")}
  {expanded()==="listsTagsAndDeadlines"&&<>
   <Caption label={t("list")}/>{choose("projectId","filterList",[["none",t("inbox")],...projects.options()])}{projects.more()}
   <Caption label={t("section")}/>{choose("sectionId","filterSection",sections.options())}{sections.more()}
   <Caption label={t("tag")}/>{choose("tagId","filterTag",tags.options())}{tags.more()}
   {dateField("dueFrom","dueFrom")}{dateField("dueUntil","dueThrough")}
  </>}
  {group("saveCurrentFilter","reeflat-bookmark")}
  {expanded()==="saveCurrentFilter"&&<>
   <Field ctx={c} label={t("filterName")} value={name()} change={name.set} submit={save} placeholder={t("filterName")}/>
   <Action ctx={c} label={t("saveFilter")} icon="reeflat-check" disabled={!name().trim()||c.locked} press={save}/>
   {error()&&<Text style={{color:muted()}}>{t("filterSaveIncomplete")}</Text>}
  </>}
  <Action ctx={c} text={muted()} small label={t("manageFilters")} icon="reeflat-settings" press={node=>manage(c,node,"saved-view")}/>
  {c.compact&&group("listActions","reeflat-more")}
  {expanded()==="listActions"&&p.actions.map(item=>item.children?
   <View class="flex-row items-center" style={{gap:8}}>
    <View style={{flex:1}}><Caption label={item.label} icon="reeflat-layers"/></View>
    <View style={{flex:2}}><Choice ctx={c} label={item.label} value={String(item.children.findIndex(child=>child.checked))}
     items={item.children.map((child,i)=>[String(i),child.label])} change={value=>item.children?.[Number(value)]?.press?.()}/></View>
   </View>:<Action ctx={c} label={item.label} icon={item.icon} disabled={item.disabled} press={async()=>{if(await p.close())await item.press?.();}}/>)}
 </View>;
}
