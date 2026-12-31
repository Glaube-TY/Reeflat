import {View,Text,effect,signal,untracked,cleanup,type ViewRef} from "nsh";
import {SettingSwitch} from "../../../apps/ui/SettingsControls";
import {ColorChoice} from "../../../apps/ui/SharedControls";
import {appearanceTokens as theme} from "../../../apps/ui/native-appearance";
import {taskTags} from "./validation";
import type {Organization,OrganizationKind,TaskRow} from "./client";
import {Action,Heading,Caption,Choice,Field,muted,popup,type TaskContext} from "./Controls";

export const organizationId=(row:Organization)=>row.viewId??row.tagId??row.sectionId??row.projectId!;
export function organizations(c:TaskContext,kind:OrganizationKind,project?:()=>string|undefined,archived=()=>false,taskId?:()=>string){
 const rows=signal<Organization[]>([]),cursor=signal<string|null>(null),failed=signal(false),loading=signal(false);
 let sequence=0;
 async function load(next?:string){
  const turn=++sequence;loading.set(true);
  try{
   const page=await c.api.organization(kind,next,"",project?.(),archived(),taskId?.());
   if(turn!==sequence)return;
   rows.set(next?[...rows(),...page.items]:page.items);cursor.set(page.nextCursor);failed.set(false);
  }catch{if(turn===sequence)failed.set(true);}finally{if(turn===sequence)loading.set(false);}
 }
 effect(()=>{c.version;project?.();archived();taskId?.();untracked(()=>void load());});
 cleanup(()=>sequence++);
 const more=()=>failed()||cursor()?<Action ctx={c} disabled={loading()} label={c.t(failed()?"reload":"loadMore")} press={()=>load(failed()?undefined:cursor()??undefined)}/>:null;
 const options=()=>rows().map(row=>[organizationId(row),row.name] as [string,string]);
 return {rows,cursor,load,loading,failed,more,options};
}
export function manage(c:TaskContext,node:ViewRef,kind:OrganizationKind){
 return popup(c,node,c.t("manageOrganization."+kind),()=><OrganizationManager ctx={c} kind={kind}/>,480,undefined,"center");
}
export function OrganizationManager(p:{ctx:TaskContext;kind:OrganizationKind}){
 const {ctx:c,kind}=p,t=c.t,name=signal(""),project=signal(""),archived=signal(false),error=signal(false);
 const list=organizations(c,kind,undefined,archived),projects=kind==="section"?organizations(c,"project"):undefined;
 async function save(row:Organization|null,values:Record<string,unknown>,action="update"){
  if(c.locked)return;
  try{await c.run(()=>c.api.writeOrganization(kind,row,values,action));if(!row)name.set("");error.set(false);}catch{error.set(true);}
 }
 const create=()=>name().trim()&&save(null,{name:name().trim(),sortKey:Date.now(),...kind==="section"?{projectId:project()}:{color:""},...kind==="project"?{favorite:false,archived:false}:{}});
 function entry(row:Organization,index:number){
  const draft=signal(row.name),commit=()=>draft()!==row.name&&save(row,{name:draft()});
  return <View class="flex-row items-center flex-wrap" style={{gap:4}}>
   <View style={{flexGrow:1,minWidth:120}}><Field ctx={c} label={t("name")} value={draft()} disabled={c.locked} change={draft.set} submit={commit} blur={commit}/></View>
   {kind!=="section"&&kind!=="saved-view"&&<ColorChoice touch={c.touch} label={t("color")+row.name} locale={c.locale} value={row.color??""} disabled={c.locked} onChange={color=>void save(row,{color})}/>}
   <Action ctx={c} only label={t("moveUp")} icon="reeflat-chevron-up" disabled={c.locked||index===0} press={()=>save(row,{sortKey:Math.max(0,list.rows()[index-1].sortKey-1)})}/>
   {kind==="project"&&<>
    <Action ctx={c} only label={t(row.favorite?"unfavorite":"favoriteList")} icon="reeflat-flag" active={!!row.favorite} disabled={c.locked} press={()=>save(row,{favorite:!row.favorite})}/>
    <Action ctx={c} only label={t(row.archived?"unarchive":"archiveList")} icon="reeflat-folder-open" disabled={c.locked} press={()=>save(row,{archived:!row.archived})}/>
   </>}
   <Action ctx={c} only icon="reeflat-delete" label={t("deleteEmptyItem")} disabled={c.locked} press={()=>save(row,{},"delete")}/>
  </View>;
 }
 return <View style={{gap:8}}>
  <Heading label={t("organizationDetail."+kind)}/>
  {kind==="project"&&<View class="flex-row items-center justify-between"><Text style={{color:theme().text}}>{t("archived")}</Text><SettingSwitch title={t("archived")} touch={c.touch} checked={archived()} change={value=>archived.set(value)}/></View>}
  {list.rows().map(entry)}{list.more()}
  {projects&&<><Choice ctx={c} label={t("list2")} items={[["",t("chooseList")],...projects.options()]} value={project()} change={project.set}/>{projects.more()}</>}
  {kind!=="saved-view"&&<Field ctx={c} label={t("newName")} value={name()} disabled={c.locked||!!projects&&!project()} placeholder={t("namePressEnterToAdd")} change={name.set} submit={create}/>}
  {error()&&<><Text role="alert" style={{color:theme().danger}}>{t("operationIncompleteMoveAssociatedTasksOrCheckThe")}</Text><Action ctx={c} label={t("checkAndReload")} press={async()=>{if(c.api.uncertain)await c.api.reconcile();await list.load();error.set(false);}}/></>}
 </View>;
}
export function TaskOrganization(p:{ctx:TaskContext;row:TaskRow;disabled:boolean}){
 const c=p.ctx,t=c.t,projects=organizations(c,"project"),sections=organizations(c,"section",()=>p.row.projectId??undefined),tags=organizations(c,"tag",undefined,undefined,()=>p.row.taskId);
 const linked=signal<string[]>([]),cursor=signal<string|null>(null),loading=signal(false),failed=signal(false);
 const attached=()=>p.row.tagIds.startsWith("@")?linked():taskTags(p.row.tagIds);
 let selection=0;
 async function loadTags(next?:string){
  const turn=++selection;
  loading.set(true);
  try{
   const page=await c.api.tags(p.row.taskId,next);
   if(turn!==selection)return;
   linked.set(page.items);cursor.set(page.nextCursor);failed.set(false);
  }catch{if(turn===selection)failed.set(true);}
  finally{if(turn===selection)loading.set(false);}
 }
 effect(()=>{
  c.version;p.row.taskId;
  if(p.row.tagIds.startsWith("@"))untracked(()=>void loadTags());
  else{selection++;linked.set([]);cursor.set(null);failed.set(false);loading.set(false);}
 });
 cleanup(()=>selection++);
 async function toggleTag(tagId:string,desired:boolean){
  const taskId=p.row.taskId;
  if(p.disabled||!await c.before()||taskId!==p.row.taskId)return;
  await c.run(async()=>{
   const row=await c.api.read(taskId);
   return c.api.changeTag(row,tagId,desired);
  });
 }
 function lookup(list:ReturnType<typeof organizations>,id:string|null){return list.rows().find(item=>organizationId(item)===id)?.name;}
 function locate(list:ReturnType<typeof organizations>,ids:(string|null)[]){
  const cursor=list.cursor();
  if(cursor&&!list.loading()&&!list.failed()&&ids.some(id=>id&&!lookup(list,id)))untracked(()=>void list.load(cursor));
 }
 effect(()=>{locate(projects,[p.row.projectId]);locate(sections,[p.row.sectionId]);});
 async function save(patch:Partial<TaskRow>){
  if(p.disabled||!await c.before())return;
  await c.run(async()=>c.api.save(await c.api.read(p.row.taskId),patch));
 }
 const location=()=>[lookup(projects,p.row.projectId)??t(p.row.projectId?"currentList":"inbox"),lookup(sections,p.row.sectionId)].filter(Boolean).join(" / ");
 return <View class="flex-row flex-wrap items-center">
  <Action ctx={c} label={location()} icon={p.row.projectId?"reeflat-folder-open":"reeflat-inbox"} disabled={p.disabled} press={node=>popup(c,node,t("listAndSection"),()=><>
   <Caption label={t("list")}/><Choice ctx={c} label={t("taskList")} value={p.row.projectId??""} items={[["",t("inbox")],...projects.options()]} change={value=>save({projectId:value||null,sectionId:null})}/>{projects.more()}
   <Caption label={t("section")}/><Choice ctx={c} label={t("taskSection")} disabled={!p.row.projectId} value={p.row.sectionId??""} items={[["",t("noSection")],...sections.options()]} change={value=>save({sectionId:value||null})}/>{sections.more()}
  </>)}/>
  <Action ctx={c} only={!attached().length} label={attached().map(id=>lookup(tags,id)).filter(Boolean).join(", ")||t("taskTags")} icon="reeflat-tag" disabled={p.disabled} press={node=>popup(c,node,t("taskTags"),()=><>
   {!tags.rows().length&&<Caption label={t("manageTagsInTaskNavigation")}/>}
   {tags.rows().map(tag=><Action ctx={c} label={tag.name} active={tag.attached===true} disabled={p.disabled||tags.loading()||tags.failed()||tag.attached===undefined} press={()=>toggleTag(tag.tagId!,!tag.attached)}/>)}
   {(failed()||!!cursor())&&<Action ctx={c} disabled={loading()} label={t(failed()?"reload":"moreAssignedTags")} press={()=>loadTags(failed()?undefined:cursor()??undefined)}/>}
   {tags.more()}
  </>)}/>
 </View>;
}
