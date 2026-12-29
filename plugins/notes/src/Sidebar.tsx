import {View,Text,Scroll,signal,cleanup,effect,untracked,type ViewRef} from "nsh";
import type {JSX} from "nsh/jsx-runtime";
import {Input} from "../../../apps/ui/FormControls";
import {Button,Icon,ring} from "../../../apps/ui/ShellControls";
import {VirtualList} from "../../../apps/ui/SharedControls";
import {DocumentIcon} from "../../../apps/ui/DocumentIcon";
import {appearanceTokens as theme} from "../../../apps/ui/native-appearance";
import type {Point} from "../../../apps/ui/layers";
import {translate} from "../i18n/messages.mts";
import type {NotesClient,NoteRow,NoteTag} from "./client";
import {noteSettings,type NotePreferences} from "./Settings";

type Branch={items:NoteRow[];version:string;filter:string;tags?:NoteTag[];next?:string|null;busy?:boolean;error?:boolean};
type Entry={key:string;depth:number;row?:NoteRow;tag?:NoteTag;branch?:string};
const tabs=["documents","outline","tags"] as const;
type Tab=typeof tabs[number];
type Controls={showTag:(tag:string)=>void;reveal:()=>void};
export function NotesSidebar(p:{api:NotesClient;preferences:NotePreferences;id:string;locale:"zh"|"en";touch:boolean;single:boolean;version:string;disabled:boolean;visible:boolean;
 importing:boolean;importError:string;importNote:()=>Promise<void>;imported:boolean;openImported:()=>void;
 bind:(controls:Controls)=>void;outline:()=>JSX.Element;query:(value:string)=>void;fold:(collapse:boolean)=>void;create:()=>void;addTag:()=>void;
 back:()=>void;select:(row:NoteRow)=>void;first:(row:NoteRow)=>void;menu:(row:NoteRow,point:Point,origin:ViewRef)=>void}){
 const focusedSearch=signal(false);
 const t=(name:string)=>translate(p.locale,"notes."+name);
 const tab=signal<Tab>("documents"),drafts=signal({documents:"",tags:"",outline:""}),query=signal(""),expanded=signal(new Set<string>());
 const revision=signal(0),failed=signal(false);
 const branches=new Map<string,Branch>(),nodes=new Map<string,ViewRef>();
 const reader=new AbortController();
 let timer:ReturnType<typeof setTimeout>,composing=false,origin:ViewRef,scroll:(index:number)=>void,locating=0;
 const size=()=>p.touch?48:32,rowHeight=()=>p.touch?48:30;
 const invalidate=()=>revision.set(untracked(revision)+1);
 cleanup(()=>{clearTimeout(timer);reader.abort();locating++;});
 let last="";
 const pending=new Set<string>();
 async function readBranch<T>(request:(cursor?:string)=>Promise<{items:T[];nextCursor:string|null}>,cursor:string|undefined,limit:number,abort:AbortSignal){
  const page=await request(cursor);
  while(!abort.aborted&&page.nextCursor&&page.items.length<limit){
   const next=await request(page.nextCursor);
   page.items.push(...next.items);page.nextCursor=next.nextCursor;
   if(!next.items.length)break;
  }
  return page;
 }
 async function load(key:string,more=false,refresh=false){
  const filter=key==="tags"||key==="search"?query():"";
  let before=branches.get(key);
  if(before&&before.filter!==filter){
   pending.delete(key);before=undefined;
  }
  if(before&&before.version!==last)refresh=true;
  if(before?.busy){if(refresh)pending.add(key);return;}
  if(!refresh&&before&&!before.error&&(!more||!before.next))return;
  const branch:Branch=before??{items:[],version:last,filter},cursor=refresh?undefined:branch.next??undefined,abort=reader.signal;
  branches.set(key,branch);branch.version=last;branch.busy=true;branch.error=false;invalidate();
  try{
   if(key==="tags"){
    const page=await readBranch<NoteTag>(next=>p.api.tags(filter,next,undefined,abort),cursor,refresh?branch.tags?.length??0:0,abort);
    if(abort.aborted)return;
    branch.tags=refresh?page.items:[...branch.tags??[],...page.items];branch.next=page.nextCursor;
   }else{
    const page=await readBranch<NoteRow>(next=>key.startsWith("#")?p.api.collection({kind:"tag",tag:key.slice(1)},next,undefined,abort):
     key==="search"?p.api.collection({kind:"search",query:filter},next,undefined,abort):p.api.children(key||null,next,undefined,abort),cursor,refresh?branch.items.length:0,abort);
    if(abort.aborted)return;
    if(refresh)branch.items=page.items;else branch.items.push(...page.items);
    branch.next=page.nextCursor;
    if(!refresh&&!key&&!cursor&&page.items.length)p.first(page.items[0]);
   }
  }catch{if(!abort.aborted)branch.error=true;}
  finally{branch.busy=false;if(!abort.aborted&&branches.get(key)===branch){invalidate();if(pending.delete(key)&&p.visible&&(key===root()||expanded().has(key)))void load(key,false,true);}}
 }
 const root=()=>tab()==="tags"?"tags":query()?"search":"";
 function reset(){
  invalidate();failed.set(false);
  if(tab()==="outline"){p.query(query());return;}
  const page=tab(),key=root();
  void load(key).then(()=>{
   if(reader.signal.aborted||!p.visible||tab()!==page||root()!==key||key==="search")return;
   for(const child of expanded())if(child.startsWith("#")===(page==="tags"))void load(child);
  });
 }
 function switchTo(next:Tab){
  clearTimeout(timer);composing=false;locating++;if(tab()!==next)nodes.clear();tab.set(next);query.set(drafts()[next].trim());reset();
 }
 function search(value:string){
  drafts.set({...drafts(),[tab()]:value});clearTimeout(timer);
  if(!composing)timer=setTimeout(()=>{locating++;nodes.clear();query.set(value.trim());reset();},200);
 }
 function toggle(key:string){
  const next=new Set(expanded());
  if(!next.delete(key)){next.add(key);if(root()!=="search")void load(key);}
  expanded.set(next);
 }
 function entries(){
  revision();
  const list:Entry[]=[],seen=new Set<string>(),search=root()==="search";
  function visit(key:string,depth:number){
   const branch=branches.get(key);
   if(!branch||seen.has(key))return;
   seen.add(key);
   for(const tag of branch.tags??[]){
    const group="#"+tag.name;
    list.push({key:group,depth,tag});
    if(expanded().has(group))visit(group,depth+1);
   }
   function append(parent:string|null){
    for(const row of branch!.items){
     if(search&&row.parentId!==parent)continue;
     const id=row.fileId;
     list.push({key:key+"/"+id,depth:search?seen.size-1:depth,row});
     if(!key.startsWith("#")&&expanded().has(id)){
      if(search&&!seen.has(id)){seen.add(id);append(id);seen.delete(id);}
      else if(!search)visit(id,depth+1);
     }
    }
   }
   append(null);
   if(branch.busy&&!branch.items.length&&!branch.tags?.length||branch.error||branch.next)list.push({key:"more:"+key,depth,branch:key});
  }
  visit(root(),0);return list;
 }
 async function reveal(){
  if(!p.id)return;
  drafts.set({...drafts(),documents:""});switchTo("documents");
  const id=p.id,ticket=++locating,abort=reader.signal;
  try{
   const path:NoteRow[]=[];let cursor:string|undefined;
   do{
    const page=await p.api.collection({kind:"path",fileId:id},cursor,undefined,abort);
    if(ticket!==locating||abort.aborted)return;
    path.push(...page.items);cursor=page.nextCursor??undefined;
   }while(cursor);
   if(path.at(-1)?.fileId!==id||path.some((row,i)=>row.parentId!==(path[i-1]?.fileId??null)))throw Error("path");
   for(const row of path){
    if(ticket!==locating||abort.aborted)return;
    const key=row.parentId??"";
    if(key)expanded.set(new Set(expanded()).add(key));
    if(branches.get(key)?.busy)await new Promise<void>(resolve=>{const poll=()=>{if(abort.aborted||!branches.get(key)?.busy)resolve();else setTimeout(poll,30);};poll();});
    if(ticket!==locating||abort.aborted)return;
    if(branches.get(key)?.version!==last)await load(key);
    while(ticket===locating&&!abort.aborted&&!branches.get(key)?.items.some(item=>item.fileId===row.fileId)){
     if(!branches.get(key)?.next||branches.get(key)?.error)throw Error("missing");
     await load(key,true);
    }
   }
   if(!abort.aborted&&ticket===locating)scroll?.(entries().findIndex(item=>item.row?.fileId===id));
  }catch{if(!abort.aborted&&ticket===locating)failed.set(true);}
 }
 p.bind({showTag:tag=>{drafts.set({...drafts(),tags:tag});expanded.set(new Set(expanded()).add("#"+tag));switchTo("tags");},reveal});
 effect(()=>{
  if(!p.visible)return;
  const version=p.version;
  untracked(()=>{if(version!==last){last=version;if(tab()!=="outline")reset();}});
 });
 let revealed="";
 effect(()=>{
  const next=p.visible&&p.preferences.values().auto_reveal?p.id:"";
  if(next===revealed)return;
  revealed=next;locating++;
  if(next)untracked(()=>void reveal());
 });
 function navigate(index:number,direction:number){
  const rows=entries();
  for(let next=index+direction;next>=0&&next<rows.length;next+=direction){
   const target=rows[next];
   if(target.branch!==undefined){void load(target.branch,true);return;}
   if(!target.row)continue;
   scroll?.(next);setTimeout(()=>nodes.get(target.key)?.focus(),0);return;
  }
 }
 function render(entry:Entry,index:number){
  const {row,tag,depth,key}=entry;
  if(!row&&!tag){
   const branch=()=>{revision();return branches.get(entry.branch!);};
   return <View onLayout={()=>{if(branch()?.next&&!branch()?.error&&!branch()?.busy)void load(entry.branch!,true);}}>{branch()?.error&&<Text role="alert" style={{color:theme().danger}}>{t("cannotReadResultsYourSearchIsKept")}</Text>}
    <Button label={t(branch()?.busy?"loading":branch()?.error?"retry":"moreNotes")} variant="text" disabled={branch()?.busy} press={()=>load(entry.branch!,true)}/></View>;
  }
  if(tag)return <View class="flex-row items-center" role="button" focusable focusVisibleStyle={ring(2)} accessibilityLabel={tag.name} onPress={()=>toggle(key)} style={{height:size(),gap:6,paddingHorizontal:4}} hoverStyle={{backgroundColor:theme()["surface-soft"]}}>
    <Icon name={expanded().has(key)?"reeflat-chevron-down":"reeflat-chevron-right"} size={14}/><Icon name="reeflat-tag" size={15}/>
    <Text style={{numberOfLines:1,textOverflow:"ellipsis",flex:1,color:theme().text}}>{tag.name}</Text>{p.preferences.values().show_tag_counts&&<Text style={{color:theme()["text-muted"]}}>{tag.count}</Text>}</View>;
  const id=row!.fileId,title=row!.title||t("untitled"),selected=()=>p.id===id;
  let node:ViewRef;
  return <View class="flex-row items-center" style={{paddingLeft:Math.min(depth,4)*16,borderRadius:10,backgroundColor:p.single&&selected()?theme()["accent-soft"]:"transparent"}} onContextMenu={event=>p.menu(row!,event.pagePosition,node)}>
   {tab()==="documents"&&<Button variant="icon" icon={expanded().has(id)?"reeflat-chevron-down":"reeflat-chevron-right"} label={t(expanded().has(id)?"collapse":"expand")+title} size={14} width={p.touch?48:16} height={rowHeight()} press={()=>toggle(id)}/>}
   <View ref={element=>{node=element;nodes.set(key,node);}} role="button" focusable accessibilityLabel={title} class="flex-1 flex-row items-center" captureKeys={["ArrowUp","ArrowDown"]}
    onKeyDown={event=>{if(!event.isComposing&&["ArrowUp","ArrowDown"].includes(event.key))navigate(index,event.key==="ArrowUp"?-1:1);}}
    onPress={()=>p.select(row!)} style={{height:rowHeight(),gap:8,paddingHorizontal:4,borderRadius:5,backgroundColor:selected()&&!p.single?theme()["row-selected-bg"]:"transparent"}} focusVisibleStyle={ring(2)} hoverStyle={{backgroundColor:theme()["surface-soft"]}}>
    <DocumentIcon value={row!.icon}/><Text style={{numberOfLines:1,textOverflow:"ellipsis",flex:1,fontSize:14,color:selected()?theme().accent:theme().text}}>{title}</Text>
   </View></View>;
 }
 const settingsButton=()=><Button bind={node=>origin=node} variant="icon" icon="reeflat-settings" label={t("noteSettings")} disabled={p.disabled} height={size()} width={size()} press={()=>noteSettings(origin,p.preferences,p.locale,p.touch)}/>;
 const placeholder=()=>t(tab()==="documents"?"searchNoteTitlesOrContent":tab()==="tags"?"searchTags":"searchOutlineHeadings");
 return <View class="flex-1" style={{paddingHorizontal:12,paddingTop:p.single?4:12,paddingBottom:p.single?4:12,gap:8,borderRightWidth:p.single?0:1,borderColor:theme()["border-soft"],backgroundColor:theme().surface}}>
  <View class="flex-row items-center" style={{gap:4}}>
   {p.single&&<Button variant="icon" icon="reeflat-chevron-left" label={t("backToNote")} press={p.back} disabled={!p.id} height={size()} width={size()}/>}
   {tab()==="documents"?<View class="flex-1 flex-row items-center" role="button" accessibilityLabel={t("newNote")} focusable focusVisibleStyle={ring(2)} disabled={p.disabled} onPress={p.create} style={{gap:8,paddingHorizontal:10,height:p.touch?48:36,borderRadius:6,backgroundColor:theme()["accent-soft"]}}><Icon name="reeflat-add" color={theme().accent}/><Text style={{color:theme().accent,fontWeight:500}}>{t("newNote")}</Text></View>:<Button variant="icon" icon={tab()==="outline"?"reeflat-expand":"reeflat-add"} label={t(tab()==="documents"?"newNote":tab()==="tags"?"tagTheCurrentNote":"expandAll")} disabled={tab()==="outline"?!p.id:p.disabled||tab()==="tags"&&!p.id} height={size()} width={size()} press={()=>tab()==="documents"?p.create():tab()==="tags"?p.addTag():p.fold(false)}/>}
   {tab()!=="documents"&&<View class="flex-1"/>}
   {tab()==="documents"&&<Button variant="icon" icon="reeflat-locate" label={t("revealCurrentNote")} disabled={!p.id} height={size()} width={size()} press={reveal}/>}
   <Button variant="icon" icon="reeflat-fold-vertical" label={t(tab()==="outline"?"foldAll":tab()==="tags"?"collapseTags":"collapseNoteTree")} height={size()} width={size()} press={()=>tab()==="outline"?p.fold(true):expanded.set(new Set([...expanded()].filter(key=>key.startsWith("#")!==(tab()==="tags"))))}/>
   {p.single&&settingsButton()}
  </View>
  <View class="flex-row items-center" style={{gap:6,paddingHorizontal:8,height:p.touch?50:36,borderWidth:1,borderColor:focusedSearch()?theme().accent:"transparent",marginBottom:p.single?0:4,backgroundColor:theme()["surface-soft"],borderRadius:p.single?12:6}}>
   <Icon name="reeflat-search" size={15}/><Input variant="joined" onFocus={()=>focusedSearch.set(true)} onBlur={()=>focusedSearch.set(false)} value={drafts()[tab()]} accessibilityLabel={placeholder()} placeholder={placeholder()} onCompositionChange={event=>{composing=event.composing;search(drafts()[tab()]);}} onChange={event=>search(event.value)}
    style={{flex:1,height:p.touch?48:34}}/>
   {!!drafts()[tab()]&&<Button width={p.touch?48:32} height={p.touch?48:32} label={t("clearSearch")} variant="icon" icon="reeflat-close" size={13} press={()=>search("")}/>}
  </View>
  {p.single&&<View class="flex-row items-center" style={{paddingHorizontal:4,borderRadius:22,backgroundColor:theme()["surface-soft"]}}>
   {tabs.map((page,i)=><View class="flex-1 justify-center" role="button" focusable focusVisibleStyle={ring(2)} accessibilityLabel={t(["noteTree","outline","tags"][i])} onPress={()=>switchTo(page)} style={{height:48}}>
    <View class="items-center justify-center" style={{height:36,borderRadius:18,backgroundColor:page===tab()?theme().surface:"transparent"}}><Text style={{fontSize:13,fontWeight:500,color:page===tab()?theme().accent:theme()["text-secondary"]}}>{t(["noteTree","outline","tags"][i])}</Text></View>
   </View>)}
  </View>}
  {failed()&&<Button variant="text" label={t("cannotRevealTheCurrentNote")} press={reveal}/>}
  {tab()==="outline"?<Scroll class="flex-1">{p.outline()}</Scroll>:entries().length?<VirtualList rows={entries()} render={render} identify={item=>item.key} bind={move=>scroll=move} onEnd={()=>{const key=entries().at(-1)?.branch;if(key!==undefined&&!branches.get(key)?.error)void load(key,true);}}/>:
   <View class="flex-1">{(tab()==="tags"||!!query())&&<Text style={{fontSize:13,color:theme()["text-muted"]}}>{t(tab()==="tags"?query()?"noMatchingTags":"noTagsYet":"noMatchingNotes")}</Text>}</View>}
  {tab()==="documents"&&<>
   {!!p.importError&&<Text role="alert" style={{fontSize:13,color:theme().danger}}>{p.importError}</Text>}
   {p.imported&&<Button variant="text" label={t("openImportedNote")} height={size()} press={p.openImported}/>}
   <Button variant="text" icon="reeflat-folder-open" label={t(p.importing?"importingNote":"importNote")} height={size()} disabled={p.disabled||p.importing} press={p.importNote}/>
  </>}
  {!p.single&&<View class="flex-row items-center" style={{borderTopWidth:1,borderColor:theme()["border-soft"],paddingTop:8,gap:4}}>
   {tabs.map((page,i)=><Button variant="icon" label={t(["noteTree","outline","tags"][i])} icon={page==="documents"?"reeflat-note-tree":page==="outline"?"reeflat-outline":"reeflat-tag"} selected={page===tab()} height={size()} press={()=>switchTo(page)}/>)}
   <View class="flex-1"/>{settingsButton()}
  </View>}
 </View>;
}
