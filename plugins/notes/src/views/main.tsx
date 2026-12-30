import {platform,View,Text,signal,computed,cleanup,effect,untracked,type InputRef,type ViewRef} from "nsh";
import {Input} from "../../../../apps/ui/FormControls";
import type {JSX} from "nsh/jsx-runtime";
import {translate} from "../../i18n/messages.mts";
import {isReeflatId} from "../../../../packages/contracts/src/index";
import {Button,contextMenu,type Item} from "../../../../apps/ui/ShellControls";
import {SidebarSeparator} from "../../../../apps/ui/SharedControls";
import {DocumentIcon,DocumentIconPicker} from "../../../../apps/ui/DocumentIcon";
import {hoverPreview,type PreviewProtection} from "../../../../apps/ui/HoverPreview";
import {appearanceTokens as theme} from "../../../../apps/ui/native-appearance";
import {Editor,type MarkdownHandle} from "../../../../apps/ui/markdown/Editor";
import {native} from "../../../../apps/ui/SettingsControls";
import {assetDataURL} from "../assets";
import {allocate,invoke,type Sidebar} from "../../../../apps/ui/workbench";
import type {Point} from "../../../../apps/ui/layers";
import type {ViewProps} from "../../../../apps/ui/PluginView";
import {createNotesClient,type NoteRow,type OpenNote} from "../client";
import {noteDraft} from "../draft";
import {notePreferences} from "../Settings";
import {noteReader} from "../Reader";
import {assetRuntime,pickDocument} from "../../../../apps/ui/view-resources";
import {noteResources,NoteReferences} from "../Resources";
import {NoteAction} from "../Actions";
import {NotesSidebar} from "../Sidebar";
import {noteMerge} from "../Merge.tsx";

type Compact={id:string;protect:PreviewProtection;open:(id:string)=>Promise<void>};
export function NotesView(p:ViewProps&{compact?:Compact}){
 const compact=p.compact,zh=p.locale==="zh",t=(key:string,args?:string[])=>translate(p.locale,"notes."+key,args);
 const api=createNotesClient(p.session.operation,p.syncPolicy??"local",assetRuntime);
 const width=signal(0),sidebar=signal(244),navigation=signal(false),documentWidth=signal(0),version=signal(0);
 const action=signal<"move"|"delete"|null>(null),merging=signal(false),tagging=signal(false),tag=signal(""),tagError=signal("");
 const importing=signal(false),importError=signal(""),imported=signal<string|null>(null);
 const tagHover=signal(false),modes=signal<(()=>JSX.Element)|undefined>(undefined),outline=signal<(()=>JSX.Element)|undefined>(undefined),query=signal("");
 const refresh=()=>version.set(untracked(version)+1),writable=()=>p.available&&!p.readOnly;
 const visible=()=>p.visible!==false&&p.available;
 const prefs=notePreferences(api,()=>visible()?String(p.contentRevision):undefined);
 const draft=noteDraft(api,writable,t,zh,refresh,()=>navigation.set(false),()=>prefs.values().show_char_count),current=draft.current;
 const id=signal("");
 effect(()=>id.set(current()?.file.fileId??""));
 const title=()=>String(current()?.note.fields.title??""),icon=()=>current()?.note.fields.icon as string|null??null;
 const tags=()=>current()?.note.fields.tags as string[]??[],single=()=>width()<=600,touch=()=>p.surface().mount!=="desktop";
 const controlsDisabled=()=>!writable()||!!action()||merging()||draft.deleted()||draft.reading()||draft.turning()||draft.creating()&&!!current()?.window||!!draft.attempt()||draft.merge();
 const editor=signal<MarkdownHandle|null>(null),documentFocus=signal(false);
 const reader=noteReader(api,draft,editor,()=>navigation.set(false),visible,()=>prefs.values().show_char_count,zh,touch);
 const resources=noteResources(api,p.locale,id,source=>!!editor()?.insert(source),()=>controlsDisabled()||!current()?.file.revision,open,touch,()=>[editor(),...(editor()?.position()??[])]);
 let titleInput:InputRef,tagField:ViewRef,documentPane:ViewRef,tree:{showTag:(tag:string)=>void;reveal:()=>void};
 let titleSelection:{fileId:string;value:string;range:{start:number;end:number}}|undefined,titleFocused=false;
 let origin="",alive=true,menuTicket=0,linkTicket=0,tagIME=false,requested=false,saved:Sidebar|undefined;
 const hover=compact?undefined:hoverPreview<string>(p.session,(fileId,protect)=><NotesView {...p} compact={{id:fileId,protect,open}}/>);
 const key="notes-sidebar";
 if(!compact)void invoke<Sidebar>("platform.ui.sidebars.read").then(value=>{saved=value;sidebar.set(Math.min(640,Math.max(160,value.widths[key]??244)));},()=>{});
 async function resize(next:number){
  if(!saved)return;
  try{saved=await invoke<Sidebar>("platform.ui.sidebars.write",{key,state:saved.state,width:Math.round(next)});}
  catch{saved=await invoke<Sidebar>("platform.ui.sidebars.read");sidebar.set(saved.widths[key]??244);}
 }
 cleanup(()=>{alive=false;menuTicket++;linkTicket++;});
 effect(()=>{if(titleSelection&&titleSelection.fileId!==id())titleSelection=undefined;});
 effect(()=>{draft.blocked.set(!!action()||merging()||resources.busy()||!!tag().trim());});
 let lastRevision=p.contentRevision;
 effect(()=>{
  if(visible()&&p.contentRevision!==lastRevision){
   lastRevision=p.contentRevision;untracked(()=>void draft.refreshCurrent());
  }
 });
 async function leave(){
  if(resources.busy()||tagIME||action()||merging())return false;
  if(tagging()&&!finishTag())return false;
  return draft.leave();
 }
 async function ready(){return !resources.busy()&&!action()&&!merging()&&(!tagging()||finishTag())&&(!hover||await hover.dismiss());}
 async function select(fileId:string,detail=false){
  requested=true;menuTicket++;
  if(!isReeflatId(fileId)||!await ready()||!await draft.select(fileId))return false;
  if(detail)origin=fileId;else if(origin!==fileId)origin="";
  navigation.set(false);return true;
 }
 async function open(fileId:string){
  if(compact)return compact.open(fileId);
  if(!await select(fileId))throw Error("note_unavailable");
 }
 async function create(parent?:string|null,source?:OpenNote){
  requested=true;menuTicket++;
  if(!await ready())return false;
  origin="";navigation.set(false);
  const target=prefs.parent(source?parent??null:parent,current()?.note.fields.parentId as string|null??null);
  if(target&&parent===undefined){
   try{await api.children(target);}
   catch{draft.problem.set(zh?"所在目录已失效，请重新选择。":"Folder unavailable. Choose another folder.");return false;}
  }
  const created=await draft.create(target,source?String(source.note.fields.title):t("untitled"),source);
  if(created&&alive)titleInput?.focus();
  return created;
 }
 async function importNote(){
  if(importing()||!writable()||!await ready())return;
  importing.set(true);importError.set("");imported.set(null);
  try{
   const staged=await pickDocument();
   if(!staged||!alive||!writable())return;
   requested=true;
   const result=await api.importDocument(staged);
   if(alive){refresh();imported.set(result.fileId);}
  }catch(error){
   const code=error instanceof Error?error.message:"";
   if(alive)importError.set(t(code==="invalid_utf8"?"noteEncodingRequired":code==="insufficient_storage"?"noteImportSpace":code==="unsupported_format"?"noteFileRequired":"noteImportFailed"));
  }finally{if(alive)importing.set(false);}
 }
 async function back(){
  if(compact)return false;
  if(tagging()){finishTag();return true;}
  if(single()&&!navigation()&&id()){
   if(!await ready()||!await draft.save())return true;
   if(origin&&origin===id()&&p.returnFromDetail){origin="";await p.returnFromDetail();}
   else navigation.set(true);
   return true;
  }
  return false;
 }
 if(compact){compact.protect(leave);void draft.select(compact.id);}
 else p.session.bind(async target=>{
  if(target.detail){
   const {operationKey,entityId}=target.detail;
   if(operationKey!=="open-source-note"||!isReeflatId(entityId))throw Error("not_found");
   const source=await p.session.operation<{id:string}>(operationKey,{id:entityId});
   if(source.id!==entityId||!await select(entityId,true))throw Error("not_found");
   if(target.focus&&!touch()){
    documentFocus.set(true);
    requestAnimationFrame(()=>{
     if(alive&&visible()&&!navigation()&&current()?.file.fileId===entityId)documentPane?.focus();
     else documentFocus.set(false);
    });
   }
  }else if(target.create&&!await create())throw Error("create_failed");
 },leave,back,()=>!resources.busy()&&!tagIME&&!action()&&!merging()&&!tagging()&&draft.canLeave());
 function first(row:NoteRow){
  if(!requested&&!current()&&!draft.reading()&&!p.surface().navigation?.detail&&!p.surface().navigation?.create){
   requested=true;void draft.select(row.fileId);
  }
 }
 async function menu(row:NoteRow,point:Point,node:ViewRef){
  const ticket=++menuTicket,fileId=row.fileId;
  if(!await ready()||ticket!==menuTicket)return;
  const valid=()=>alive&&ticket===menuTicket&&visible();
  const disabled=()=>!valid()||controlsDisabled()||!!row.conflicted;
  let state:Awaited<ReturnType<typeof api.favoriteState>>|undefined;
  if(!row.conflicted)try{state=await api.favoriteState(fileId);}catch{}
  if(!valid())return;
  const favorite=state;
  async function choose(){
   if(!favorite||disabled())return;
   menuTicket++;
   try{await api.setFavorite(fileId,favorite);refresh();}
   catch{draft.problem.set(t("unableToUpdateFavoritesTryAgain"));}
  }
  async function edit(kind:"rename"|"move"|"delete"){
   if(disabled()||!await select(fileId)||!await draft.save()||current()?.conflict)return;
   if(kind==="rename")titleInput?.focus();else action.set(kind);
  }
  const items:Item[]=favorite||row.conflicted?[{label:t(favorite?.favorite?"removeFromFavorites":"addToFavorites"),disabled:disabled(),press:choose}]:[
   {label:zh?"收藏状态不可用":"Favorite status unavailable",disabled:true},
   {label:t("retry"),press:()=>valid()&&menu(row,point,node)}];
  items.push({label:t("rename"),disabled:disabled(),press:()=>edit("rename")},{label:t("newChildNote"),disabled:disabled(),press:()=>!disabled()&&create(fileId)},
   {label:t("move"),disabled:disabled(),press:()=>edit("move")},{label:t("delete"),divider:true,danger:true,disabled:disabled(),press:()=>edit("delete")});
  contextMenu(p.workspaceMenu?"panel":"button",point,items,p.workspaceMenu?.()??[],p.locale,node);
 }
 async function finished(){
  const previous=action();action.set(null);draft.blocked.set(false);
  if(previous==="delete"){draft.clear();requested=false;navigation.set(true);}else await draft.refreshCurrent();
  refresh();
 }
 function addTag(){if(!controlsDisabled()){navigation.set(false);tagging.set(true);requestAnimationFrame(()=>tagField?.focus());}}
 function finishTag(cancel=false){
  if(tagIME)return false;
  const value=tag().trim();
  if(!cancel&&value&&!tags().includes(value)&&!draft.change({tags:[...tags(),value]})){tagError.set(t("notSavedYourInputIsKeptRetry"));return false;}
  tagError.set("");tag.set("");tagging.set(false);draft.blocked.set(false);
  if(draft.pending())void draft.save();return true;
 }
 function merge(){
  if(merging()||!current())return;
  merging.set(true);noteMerge(api,current()!,p.locale,()=>!writable(),draft.resolved,()=>{merging.set(false);draft.resume();});
 }
 function hoverLink(wiki:string,anchor:ViewRef,enter:boolean){
  const ticket=++linkTicket,fileId=id();
  if(!hover||touch())return;
  if(!enter){hover.leave();return;}
  void api.resolveReference(fileId,{wiki}).then(value=>{
   if(ticket===linkTicket&&id()===fileId&&value.kind==="note")hover.enter(value.id,anchor);
  },()=>{});
 }
 const reading=()=>documentWidth()>600&&editor()?.mode()!=="split";
 function inset(){
  const target=prefs.typography().readingWidth,columns=editor()?.mode()==="split"?2:1;
  const available=Math.max(0,documentWidth()/columns);
  return width()<=680||available<440?12:target?Math.max(20,(available-target)/2):20;
 }
 function status(){
  return <View class="flex-row items-center" style={{flexShrink:1,gap:8}}>
   <Text role="status" style={{numberOfLines:resources.progress()?2:1,textOverflow:"ellipsis",flexShrink:1,fontSize:12,color:draft.problem()||resources.error()?theme().danger:theme()["text-muted"]}}>
    {resources.error()||draft.problem()||resources.progress()||reader.status()||(p.readOnly?t("readOnly"):draft.status())}
   </Text>
   {draft.deleted()||draft.merge()&&draft.pending()&&current()?.window?<Button variant="text" label={t("saveDraftAsNewNote")} press={()=>create(null,current()!)}/>:draft.merge()?<Button variant="text" label={t("mergeChanges")} press={merge}/>:
    draft.failedCreation()?<Button variant="text" label={t("retryCreate")} press={()=>create(current()?.note.fields.parentId as string|null??null,current()!)}/>:
    draft.problem()&&draft.pending()&&!draft.attempt()?<Button variant="text" label={t("retry")} press={draft.save}/>:null}
   {draft.parked().size>0&&<Button variant="text" label={t("previousNoteUnsaved")} press={()=>select(draft.parked().keys().next().value!)}/>}
  </View>;
 }
 function count(value:number){
  return <View class="flex-row items-center" style={{paddingLeft:20,paddingRight:12,paddingVertical:4,gap:12}}>
   <NoteReferences api={api} fileId={id()} locale={p.locale} touch={touch()} open={open} hover={(target,node)=>{if(!touch())hover?.enter(target,node);}} leave={()=>hover?.leave()}/>
   <View class="flex-1"/>{prefs.values().show_char_count&&reader.count(value)!==undefined&&<Text style={{fontSize:12,color:theme()["text-muted"]}}>{reader.count(value)} {zh?"字符":"characters"}</Text>}{status()}</View>;
 }
 const hasDocument=computed(()=>!!id());
 const content=()=><Editor embedded touch={touch()} locale={p.locale} resetToken={id()} label={t("markdownContent")} bind={editor.set}
   fontSize={prefs.typography().fontSize} lineHeight={prefs.typography().lineHeight} countEnabled={!compact&&prefs.values().show_char_count}
   stream={reader.stream()} onNavigate={reader.navigate} onWindowEdge={reader.edge} onFind={compact?undefined:reader.find}
   options={compact?{mode:"live",toolbar:false}:undefined} modeTarget={compact?undefined:modes.set} outlineTarget={compact?undefined:outline.set} outlineQuery={query()} onOutlineNavigate={()=>navigation.set(false)}
   status={compact?undefined:status} tools={compact?undefined:resources.tools} readingInset={compact?0:inset()} visible={visible()} count={compact?false:count}
   source={draft.body()} onAdopt={draft.adopt} onDiverge={draft.edit} onChange={draft.edit} onFocusChange={draft.focus} readOnly={controlsDisabled()||!!current()?.window} onCompositionChange={active=>active?draft.composing.set(true):draft.resume()}
   onLink={resources.link} onFiles={resources.files} onSave={draft.save} image={resources.image} onHoverLink={hoverLink} completions={resources.completions}/>;
 if(compact)return <View class="flex-1" style={{padding:16,gap:8}}>
  {hasDocument()?<><View role="button" focusable accessibilityLabel={title()} onPress={()=>compact.open(id())} class="flex-row items-center" style={{gap:8,paddingVertical:4}}><DocumentIcon value={icon()}/><Text style={{numberOfLines:1,textOverflow:"ellipsis",flex:1,fontWeight:600,color:theme().text}}>{title()}</Text></View>
   {content()}{(draft.problem()||draft.pending()||current()?.window||p.readOnly)&&status()}</>:draft.problem()?<Button label={t("retry")} press={()=>draft.select(compact.id)}/>:<Text style={{color:theme().text}}>{t("loading2")}</Text>}
 </View>;
 const showTree=()=>!single()||navigation()||!id(),showDocument=()=>!single()||!!id()&&!navigation();
 const sidebarWidth=()=>Math.min(width()*.55,sidebar());
 let edge:{x:number;y:number;id:number}|undefined;
 const titleRow=()=><View class="flex-1 flex-row items-center" style={{gap:12}}>
   <DocumentIconPicker label={t("changeDocumentIcon")} locale={p.locale} touch={touch()} value={icon()} disabled={controlsDisabled()} onSelect={async value=>draft.change({icon:value})&&await draft.save()}/>
   <Input variant="borderless" ref={node=>{titleInput=node;titleFocused=false;}} value={title()} disabled={controlsDisabled()} accessibilityLabel={t("noteTitle")}
    selectedRange={titleSelection?.fileId===id()&&titleSelection?.value===title()?titleSelection.range:undefined}
    onFocus={()=>titleFocused=true} onBlur={()=>titleFocused=false}
    onSelectionChange={({start,end})=>{if(titleFocused&&visible()&&id()&&!draft.composing()&&!draft.deleted())titleSelection={fileId:id(),value:title(),range:{start,end}};}}
    onChange={event=>draft.change({title:event.value})} onCompositionChange={event=>event.composing?draft.composing.set(true):draft.resume()} onSubmit={()=>void draft.save()}
    style={{flex:1,minWidth:0,padding:0,paddingRight:4,borderWidth:0,height:touch()?44:40,fontSize:width()<=680?26:documentWidth()<500?22:29,fontWeight:600,color:theme()["editor-text"],backgroundColor:"transparent"}}/>
  </View>;
 return <View class="flex-1 flex-row" style={{overflow:"hidden",backgroundColor:theme().surface}} onLayout={event=>width.set(event.bounds.size.width)}>
  <View style={{width:single()?width():sidebarWidth(),display:showTree()?"flex":"none"}}>
   <NotesSidebar preferences={prefs} api={api} locale={p.locale} touch={touch()} single={single()} visible={visible()} id={id()} version={version()+"/"+p.contentRevision}
    importing={importing()} importError={importError()} importNote={importNote} imported={!!imported()} openImported={()=>{const file=imported();if(file){imported.set(null);void select(file);}}}
    disabled={!writable()||!!action()||draft.creating()||merging()} bind={value=>tree=value} query={query.set} outline={()=>outline()?.()??<Text style={{color:theme()["text-muted"]}}>{t("selectANote")}</Text>}
    fold={folded=>editor()?.foldOutline(folded)} create={()=>void create()} addTag={addTag} back={()=>navigation.set(false)} first={first} select={row=>void select(row.fileId)} menu={menu}/>
   {!single()&&<View class="absolute" style={{right:-4,top:0,bottom:0}}><SidebarSeparator name={t("resizeNotesSidebar")} width={sidebarWidth()} container={width()} min={160} max={640} onResize={sidebar.set} onCommit={resize}/></View>}
  </View>
  <View class="flex-1" ref={node=>documentPane=node} focusable={documentFocus()} onBlur={()=>documentFocus.set(false)} onLayout={event=>documentWidth.set(event.bounds.size.width)} style={{flexDirection:"column",display:showDocument()?"flex":"none",backgroundColor:theme()["editor-bg"],overflow:"hidden"}}
   onTouchStart={event=>edge=single()&&event.pageX<=24?{x:event.pageX,y:event.pageY,id:event.identifier}:undefined}
   onTouchEnd={event=>{if(edge&&event.identifier===edge.id&&event.pageX-edge.x>60&&Math.abs(event.pageY-edge.y)<40)void back();edge=undefined;}} onTouchCancel={()=>edge=undefined}>
   {hasDocument()?<View class="flex-1" style={{flexDirection:"column"}}>
    <View style={{paddingLeft:reading()?Math.max(8,inset()-45):inset(),paddingRight:width()<=680?12:20,paddingTop:single()?0:width()<=680?16:20,paddingBottom:single()?0:width()<=680?8:4,gap:single()?0:4}}>
     <View class="flex-row items-center" style={{gap:8,minHeight:single()?44:0}}>
      {single()&&<Button variant="icon" icon="reeflat-chevron-left" label={t("noteNavigation")} height={touch()?44:32} width={touch()?44:32} press={()=>void back()}/>}
      {single()?<View class="flex-1"/>:titleRow()}
      {!!p.assistant&&p.available&&!draft.deleted()&&!!current()?.file.revision&&<Button variant="icon" icon="reeflat-assistant" height={touch()?44:32} width={touch()?44:32} label={t("shareWithAssistant")} disabled={draft.pending()||!title().trim()} press={async()=>{const shown=current();if(shown?.file.revision&&!draft.deleted()&&!draft.pending()&&p.available)await p.assistant?.share({pluginKey:"notes",entityId:shown.file.fileId,title:title().slice(0,80)});}}/>}
      <Button variant="icon" icon="reeflat-search" height={touch()?44:32} width={touch()?44:32} label={zh?"在文档中查找":"Find in document"} press={reader.find}/>
      {modes()?.()}
     </View>
     {single()&&<View class="flex-row items-center">{titleRow()}</View>}
    </View>
    {!!draft.titleError()&&<Text role="alert" style={{paddingVertical:10,paddingHorizontal:20,color:theme().warning,backgroundColor:theme()["warning-soft"]}}>{draft.titleError()}</Text>}
    <View class="flex-row flex-wrap items-center" onMouseEnter={()=>tagHover.set(true)} onMouseLeave={()=>tagHover.set(false)} style={{paddingHorizontal:inset(),gap:4,paddingBottom:single()?4:8}}>
     {tags().map((value,index)=><View class="flex-row items-center">
      <View class="absolute" style={{pointerEvents:"none",top:touch()?10:0,left:0,right:0,height:24,backgroundColor:theme()["surface-soft"],borderRadius:6}}/>
      <Button variant="ghost" label={value} width={touch()&&value.length<2?44:undefined} height={touch()?44:24} fontSize={12} press={()=>{tree.showTag(value);navigation.set(true);}}/>
      <Button variant="icon" icon="reeflat-close" disabled={controlsDisabled()} size={12} label={t("removeTag",[value])} height={touch()?44:24} width={touch()?44:20} press={()=>draft.change({tags:tags().filter((_,i)=>i!==index)})}/>
     </View>)}
     {tagging()?<Input variant="compact" accessibilityLabel={t("documentTag")} ref={node=>tagField=node} value={tag()} placeholder={t("tagName")} onChange={event=>tag.set(event.value)} onCompositionChange={event=>tagIME=event.composing}
      onSubmit={()=>finishTag()} onBlur={()=>finishTag()} style={{width:128,height:touch()?44:28,color:theme().text,backgroundColor:theme()["input-bg"]}}/>:
      <View style={{opacity:touch()||tagHover()?1:0}}><Button variant="ghost" icon="reeflat-tag" color={theme()["text-muted"]} label={t("addDocumentTag")} height={touch()?44:24} size={14} fontSize={12} disabled={controlsDisabled()} press={addTag}/></View>}
     {!!tagError()&&<Text role="alert" style={{color:theme().danger}}>{tagError()}</Text>}
    </View>
    {action()&&<NoteAction kind={action()!} api={api} value={current()!} locale={p.locale} readOnly={!writable()} cancel={()=>{action.set(null);titleInput?.focus();}} done={finished}/>}
    {reader.bar()}
    {content()}
   </View>:<View class="flex-1 items-center justify-center">{(draft.problem()||draft.reading())&&<Text style={{color:theme()["text-muted"]}}>{draft.problem()||t("loading2")}</Text>}
    <Button label={t("newNote")} disabled={!writable()} press={()=>create()}/></View>}
  </View>
 </View>;
}
