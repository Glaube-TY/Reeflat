import {View,Text,signal,effect,cleanup} from "nsh";
import {appearanceTokens as theme} from "../../../apps/ui/native-appearance";
import type {TaskRow,Activity} from "./client";
import {Action,Field,popup,muted,type TaskContext} from "./Controls";

export function TaskParent(p:{ctx:TaskContext;row:TaskRow;disabled:boolean;close:()=>Promise<boolean>}){
 const c=p.ctx,t=c.t,parent=signal<TaskRow|null>(null),failed=signal(false);
 if(p.row.parentId)void c.api.read(p.row.parentId).then(parent.set,()=>failed.set(true));
 function picker(dismiss:()=>Promise<boolean>){
  const query=signal(""),rows=signal<TaskRow[]>([]),cursor=signal<string|null>(null),error=signal(false);
  let turn=0;
  async function load(next?:string){
   const token=++turn;
   try{const page=await c.api.page({collection:"all",query:query(),sort:"title",...(next?{cursor:next}:{})});
    if(token===turn){rows.set(next?[...rows(),...page.items]:page.items);cursor.set(page.nextCursor);error.set(false);}
   }catch{if(token===turn)error.set(true);}
  }
  effect(()=>{query();const timer=setTimeout(()=>void load(),180);cleanup(()=>clearTimeout(timer));});
  async function save(parentId:string|null){
   if(!await c.before())return;
   try{await c.run(async()=>c.api.save(await c.api.read(p.row.taskId),{parentId}));await dismiss();await p.close();}catch{error.set(true);}
  }
  return <><View class="flex-row items-center" style={{gap:6}}><View style={{flex:1}}><Field ctx={c} bind={node=>{if(node)requestAnimationFrame(()=>node.focus());}} label={t("searchParentTasks")} placeholder={t("searchTasks")} value={query()} change={query.set}/></View>
   <Action ctx={c} label={t("makeATopLevelTask")} press={()=>save(null)}/></View>
   {rows().filter(row=>row.taskId!==p.row.taskId).map(row=><Action ctx={c} small disabled={c.locked} label={row.title} press={()=>save(row.taskId)}/>)}
   {cursor()&&<Action ctx={c} label={t("loadMore")} press={()=>load(cursor()!)}/>}
   {error()&&<Text role="alert" style={{color:muted()}}>{t("parentChangeIncompleteATaskCannotBecomeIts")}</Text>}
  </>;
 }
 return <View>
  {parent()&&<Action ctx={c} label={parent()!.title} icon="reeflat-parent-folder" press={async()=>{await p.close();await c.inspect(parent()!);}}/>}
  {!p.disabled&&<Action ctx={c} label={t("parentTask")} icon="reeflat-note-tree" press={node=>popup(c,node,t("changeParentTask"),picker,480,undefined,"center")}/>}
  {failed()&&<Text style={{color:muted()}}>{t("parentTaskCouldNotBeRead")}</Text>}
 </View>;
}
export function TaskHistory(p:{ctx:TaskContext;row:TaskRow;disabled:boolean;close:()=>Promise<boolean>}){
 const c=p.ctx,t=c.t,expanded=signal(false),items=signal<Activity[]>([]),cursor=signal<string|null>(null),failed=signal(false);
 async function load(next?:string){
  try{const page=await c.api.history(p.row.taskId,next);items.set(next?[...items(),...page.items]:page.items);cursor.set(page.nextCursor);failed.set(false);}catch{failed.set(true);}
 }
 return <View style={{borderTopWidth:1,borderColor:theme()["border-soft"],paddingTop:6}}><Action ctx={c} text={muted()} expanded={expanded()} label={t("activity")} icon="reeflat-list-ordered" press={()=>{expanded.set(!expanded());if(expanded())void load();}}/>
  {expanded()&&<>{items().map(event=><View class="flex-row items-center">
   <Text style={{flex:1,color:muted()}}>{t("activity."+event.kind)+" "+event.createdAt.slice(0,16).replace("T"," ")}</Text>
   <Action ctx={c} label={t("undo")} disabled={p.disabled||c.locked} press={async()=>{if(await c.before())try{await c.run(()=>c.api.undo(event));await p.close();}catch{failed.set(true);}}}/>
  </View>)}
  {cursor()&&<Action ctx={c} label={t("loadMore")} press={()=>load(cursor()!)}/>}
  {failed()&&<><Text style={{color:muted()}}>{t("historyReadOrUndoIncompleteLaterEditsAre")}</Text><Action ctx={c} label={t("reload")} press={()=>load()}/></>}
  </>}
 </View>;
}
