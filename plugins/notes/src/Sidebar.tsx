import {View,Text,Scroll,signal,cleanup,effect,untracked,type ViewRef} from "nsh";
import type {JSX} from "nsh/jsx-runtime";
import {Input} from "../../../apps/ui/FormControls";
import {Button,Icon,ring,Commands,type Item} from "../../../apps/ui/ShellControls";
import {StreamList,streamWindow,type WindowRequest} from "../../../apps/ui/StreamList";
import {DocumentIcon} from "../../../apps/ui/DocumentIcon";
import {appearanceTokens as theme} from "../../../apps/ui/native-appearance";
import {translate} from "../i18n/messages.mts";
import type {NotesClient,NoteRow,NoteTag} from "./client";
import {noteSettings,type NotePreferences} from "./Settings";

type BranchItem=NoteRow|NoteTag;
const identity=(row:BranchItem)=>"fileId" in row?row.fileId:row.name;
type Branch={window:ReturnType<typeof streamWindow<BranchItem>>;version:string;filter:string;request:number};
type Entry={key:string;depth:number;row?:NoteRow;tag?:NoteTag;branch?:string;owner?:string;back?:boolean};
const tabs=["documents","outline","tags"] as const;
type Tab=typeof tabs[number];
type Controls={showTag:(tag:string)=>void;reveal:()=>void};
export function NotesSidebar(p:{api:NotesClient;preferences:NotePreferences;id:string;locale:"zh"|"en";touch:boolean;single:boolean;version:string;disabled:boolean;visible:boolean;
 importing:boolean;importError:string;importNote:()=>Promise<void>;imported:boolean;openImported:()=>void;
 bind:(controls:Controls)=>void;outline:()=>JSX.Element;query:(value:string)=>void;fold:(collapse:boolean)=>void;create:()=>void;addTag:()=>void;
 back:()=>void;select:(row:NoteRow)=>void;first:(row:NoteRow)=>void;workspace?:()=>Item[];menu:(row:NoteRow,update:(items:Item[])=>void)=>Promise<void>}){
 const focusedSearch=signal(false);
 const t=(name:string)=>translate(p.locale,"notes."+name);
 const tab=signal<Tab>("documents"),drafts=signal({documents:"",tags:"",outline:""}),query=signal(""),expanded=signal(new Set<string>());
 const revision=signal(0),failed=signal(false);
 const branches=new Map<string,Branch>(),nodes=new Map<string,ViewRef>();
 const reader=new AbortController();
 let timer:ReturnType<typeof setTimeout>,composing=false,origin:ViewRef,scroll:(index:number)=>void,locating=0;
 const size=()=>p.touch?48:32,rowHeight=()=>p.touch?48:30;
 const invalidate=()=>revision.set(untracked(revision)+1);
 cleanup(()=>{clearTimeout(timer);reader.abort();locating++;for(const key of branches.keys())forget(key);});
 let last="";
 async function load(key:string,around?:string){
  const filter=key==="tags"||key==="search"?query():"";
  let branch=branches.get(key);
  if(branch&&branch.filter!==filter){branch.window.cancel();branches.delete(key);branch=undefined;}
  if(!branch){
   branch={filter,version:last,window:streamWindow<BranchItem>(identity),request:0};
   branches.set(key,branch);
  }else if(branch.version===last&&(!around||branch.window.rows().some(row=>"fileId" in row&&row.fileId===around)))return;
  const window=branch.window,ticket=++branch.request;
  const read=({cursor,signal,around}:WindowRequest)=>{
   if(key==="tags")return p.api.tags(filter,cursor,undefined,signal,around);
   if(key.startsWith("#"))return p.api.collection({kind:"tag",tag:key.slice(1)},cursor,undefined,signal,around);
   if(key==="search")return p.api.collection({kind:"search",query:filter},cursor,undefined,signal,around);
   return p.api.children(key||null,cursor,undefined,signal,around);
  };
  const refresh=!!window.page()&&!around;
  branch.version=last;
  invalidate();
  if(refresh)await window.refresh(read);else await window.start(read,around);
  if(reader.signal.aborted||branches.get(key)!==branch||branch.request!==ticket)return;
  if(refresh&&window.error()&&!window.busy())await window.start(read);
  if(reader.signal.aborted||branches.get(key)!==branch||branch.request!==ticket)return;
  const first=window.rows()[0];
  if(!refresh&&!around&&!key&&first&&"fileId" in first)p.first(first);
 }
 function advance(key:string,back=false,manual=false){
  const window=branches.get(key)?.window;
  if(!window||window.busy())return;
  if(window.error()){if(manual)void window.retry();return;}
  if(back)void window.previous();else void window.next();
 }
 function forget(key:string){
  branches.get(key)?.window.cancel();
  branches.delete(key);
 }
 const root=()=>tab()==="tags"?"tags":query()?"search":"";
 function reset(){
  for(const key of branches.keys())if(tab()==="outline"||key!==root()&&(key.startsWith("#")!==(tab()==="tags")||!expanded().has(key)||root()==="search"))forget(key);
  invalidate();failed.set(false);
  if(tab()==="outline"){p.query(query());return;}
  const page=tab(),key=root();
  void load(key).then(()=>{
   if(reader.signal.aborted||!p.visible||tab()!==page||root()!==key||key==="search")return;
   for(const item of entries()){
    const child=item.row?.fileId??item.key;
    if((item.row||item.tag)&&expanded().has(child)&&child.startsWith("#")===(page==="tags"))void load(child);
   }
  });
 }
 function switchTo(next:Tab){
  clearTimeout(timer);composing=false;locating++;if(tab()!==next)nodes.clear();tab.set(next);query.set(drafts()[next].trim());reset();
 }
 function search(value:string){
  drafts.set({...drafts(),[tab()]:value});clearTimeout(timer);
  if(tab()!=="outline"&&value.trim()!==query()){
   locating++;
   for(const key of branches.keys())if(branches.get(key)?.window.busy())forget(key);
  }
  if(!composing)timer=setTimeout(()=>{locating++;nodes.clear();query.set(value.trim());reset();},200);
 }
 function toggle(key:string){
  const next=new Set(expanded());
  if(!next.delete(key)){next.add(key);if(root()!=="search")void load(key);}
  else forget(key);
  expanded.set(next);
 }
 function entries(){
  revision();
  const list:Entry[]=[],seen=new Set<string>(),search=root()==="search";
  function visit(key:string,depth:number){
   const window=branches.get(key)?.window;
   if(!window||seen.has(key))return;
   seen.add(key);
   const rows=window.rows();
   if(window.back())list.push({key:"back:"+key+":"+(rows.length?identity(rows[0]):""),depth,branch:key,back:true});
   const children=new Map<string|null,NoteRow[]>();
   for(const item of window.rows()){
    if("fileId" in item){
     const parent=search&&item.parentId&&window.rows().some(row=>"fileId" in row&&row.fileId===item.parentId)?item.parentId:null;
     const siblings=children.get(parent)??[];
     siblings.push(item);
     children.set(parent,siblings);
    }else{
     const group="#"+item.name;
     list.push({key:group,depth,tag:item,owner:key});
     if(expanded().has(group))visit(group,depth+1);
    }
   }
   const visible=new Set<string>();
   function append(parent:string|null,level:number){
    for(const row of children.get(parent)??[]){
     const id=row.fileId;
     if(visible.has(id))continue;
     visible.add(id);
     list.push({key:key+"/"+id,depth:level,row,owner:key});
     if(!key.startsWith("#")&&expanded().has(id)){
      if(search)append(id,level+1);else visit(id,level+1);
     }
    }
   }
   append(null,depth);
   if(window.busy()&&!window.rows().length||window.error()||window.more())list.push({key:"more:"+key+":"+(rows.length?identity(rows.at(-1)!):""),depth,branch:key});
  }
  visit(root(),0);
  return list;
 }
 function mark(id:string){
  const rows=entries(),row=rows.find(item=>item.key===id);
  if(row?.owner!==undefined)branches.get(row.owner)?.window.mark(row.row?.fileId??row.tag!.name);
  const keys=new Set(rows.map(item=>item.key));
  for(const key of nodes.keys())if(!keys.has(key))nodes.delete(key);
  const parents=new Set(rows.map(item=>item.row?.fileId??item.key));
  for(const key of branches.keys())if(key!==root()&&!parents.has(key)&&!branches.get(key)?.window.busy())forget(key);
 }
 function edge(back:boolean){
  const row=entries().at(back?0:-1);
  if(row?.branch!==undefined&&!!row.back===back)advance(row.branch,back);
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
    await load(key,row.fileId);
    if(ticket!==locating||abort.aborted)return;
    if(!branches.get(key)?.window.rows().some(item=>"fileId" in item&&item.fileId===row.fileId))throw Error("missing");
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
   if(target.branch!==undefined){advance(target.branch,target.back,true);return;}
   if(!target.row)continue;
   scroll?.(next);setTimeout(()=>nodes.get(target.key)?.focus(),0);return;
  }
 }
 function render(entry:Entry,index:number){
  const {row,tag,depth,key}=entry;
  if(!row&&!tag){
   const window=()=>{revision();return branches.get(entry.branch!)?.window;};
   return <View onLayout={()=>{if(!entry.back&&entry.branch!==root()&&(window()?.rows().length??0)<10)advance(entry.branch!);}}>
    {!!window()?.error()&&<Text role="alert" style={{color:theme().danger}}>{t("cannotReadResultsYourSearchIsKept")}</Text>}
    <Button label={t(window()?.busy()?"loading":window()?.error()?"retry":"moreNotes")} variant="text" disabled={window()?.busy()} press={()=>advance(entry.branch!,entry.back,true)}/></View>;
  }
  const restore=()=>{const child=row?.fileId??key;if(root()!=="search"&&expanded().has(child)&&!branches.has(child))void load(child);};
  if(tag)return <View onLayout={restore} class="flex-row items-center" role="button" focusable focusVisibleStyle={ring(2)} accessibilityLabel={tag.name} onPress={()=>toggle(key)} style={{height:size(),gap:6,paddingHorizontal:4}} hoverStyle={{backgroundColor:theme()["surface-soft"]}}>
    <Icon name={expanded().has(key)?"reeflat-chevron-down":"reeflat-chevron-right"} size={14}/><Icon name="reeflat-tag" size={15}/>
    <Text style={{numberOfLines:1,textOverflow:"ellipsis",flex:1,color:theme().text}}>{tag.name}</Text>{p.preferences.values().show_tag_counts&&<Text style={{color:theme()["text-muted"]}}>{tag.count}</Text>}</View>;
  const id=row!.fileId,title=row!.title||t("untitled"),selected=()=>p.id===id;
  const pending=[{label:t("loading2"),disabled:true}];
  const options=signal<Item[]>(pending);
  let ticket=0;
  function loadActions(){
   const expected=++ticket;
   options.set(pending);
   void p.menu(row!,items=>{if(ticket===expected)options.set(items);});
  }
  return <Commands source="panel" items={options} locale={p.locale} workspace={p.workspace} disabled={!p.visible}
   opened={loadActions} closed={()=>{ticket++;options.set(pending);}}><View onLayout={restore} class="flex-row items-center" style={{paddingLeft:Math.min(depth,4)*16,borderRadius:10,backgroundColor:p.single&&selected()?theme()["accent-soft"]:"transparent"}}>
   {tab()==="documents"&&<Button variant="icon" icon={expanded().has(id)?"reeflat-chevron-down":"reeflat-chevron-right"} label={t(expanded().has(id)?"collapse":"expand")+title} size={14} width={p.touch?48:16} height={rowHeight()} press={()=>toggle(id)}/>}
   <View ref={element=>nodes.set(key,element)} role="button" focusable accessibilityLabel={title} class="flex-1 flex-row items-center" captureKeys={["ArrowUp","ArrowDown"]}
    onKeyDown={event=>{if(!event.isComposing&&["ArrowUp","ArrowDown"].includes(event.key))navigate(index,event.key==="ArrowUp"?-1:1);}}
    onPress={()=>p.select(row!)} style={{minHeight:rowHeight(),gap:8,paddingHorizontal:4,borderRadius:5,backgroundColor:selected()&&!p.single?theme()["row-selected-bg"]:"transparent"}} focusVisibleStyle={ring(2)} hoverStyle={{backgroundColor:theme()["surface-soft"]}}>
    <DocumentIcon value={row!.icon}/><Text style={{numberOfLines:1,textOverflow:"ellipsis",flex:1,fontSize:14,color:selected()?theme().accent:theme().text}}>{title}</Text>
   </View></View></Commands>;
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
  <View class="flex-row items-center" style={{gap:6,paddingHorizontal:8,borderWidth:1,borderColor:focusedSearch()?theme().accent:"transparent",marginBottom:p.single?0:4,backgroundColor:theme()["surface-soft"],borderRadius:p.single?12:6}}>
   <Icon name="reeflat-search" size={15}/><Input variant="joined" onFocus={()=>focusedSearch.set(true)} onBlur={()=>focusedSearch.set(false)} value={drafts()[tab()]} accessibilityLabel={placeholder()} placeholder={placeholder()} onCompositionChange={event=>{composing=event.composing;search(drafts()[tab()]);}} onChange={event=>search(event.value)}
    style={{flex:1,height:p.touch?48:34}}/>
   {!!drafts()[tab()]&&<Button width={p.touch?48:32} height={p.touch?48:32} label={t("clearSearch")} variant="icon" icon="reeflat-close" size={13} press={()=>search("")}/>}
  </View>
  {p.single&&<View class="flex-row items-center" style={{paddingHorizontal:4,borderRadius:22,backgroundColor:theme()["surface-soft"]}}>
   {tabs.map((page,i)=><View class="flex-1 justify-center" role="button" focusable focusVisibleStyle={ring(2)} accessibilityLabel={t(["noteTree","outline","tags"][i])} onPress={()=>switchTo(page)} style={{minHeight:48}}>
    <View class="items-center justify-center" style={{minHeight:36,borderRadius:18,backgroundColor:page===tab()?theme().surface:"transparent"}}><Text style={{fontSize:13,fontWeight:500,color:page===tab()?theme().accent:theme()["text-secondary"]}}>{t(["noteTree","outline","tags"][i])}</Text></View>
   </View>)}
  </View>}
  {failed()&&<Button variant="text" label={t("cannotRevealTheCurrentNote")} press={reveal}/>}
  {tab()==="outline"?<Scroll smoothWheel class="flex-1">{p.outline()}</Scroll>:entries().length?<StreamList rows={entries()} render={render} identify={item=>item.key} estimatedItemSize={rowHeight()} bind={move=>scroll=move} onStart={()=>edge(true)} onEnd={()=>edge(false)} onVisible={mark}/>:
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
