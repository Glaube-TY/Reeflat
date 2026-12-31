import {View,Text,signal,cleanup,effect,untracked,type InputRef} from "nsh";
import {HeadingReader} from "../../../packages/markdown/src/headings";
import {Input} from "../../../apps/ui/FormControls";
import {Button} from "../../../apps/ui/ShellControls";
import {appearanceTokens as theme} from "../../../apps/ui/native-appearance";
import {codePoints} from "../../../apps/ui/markdown/revisions";
import type {MarkdownHandle} from "../../../apps/ui/markdown/Editor";
import {findLiteral} from "./document";
import type {NotesClient,OpenNote} from "./client";
import type {noteDraft} from "./draft";

export function noteReader(api:NotesClient,draft:ReturnType<typeof noteDraft>,editor:()=>MarkdownHandle|null,show:()=>void,visible:()=>boolean,counting:()=>boolean,zh:()=>boolean,touch:()=>boolean){
 const current=draft.current,opened=signal(false),query=signal(""),result=signal(""),scanning=signal(false);
 const derived=signal<{note:OpenNote;reader:HeadingReader;points?:number}>();
 let field:InputRef,search:AbortController|undefined,from=0,alive=true;
 function cancel(){search?.abort();from=0;result.set("");}
 cleanup(()=>{alive=false;cancel();});
 effect(()=>{
  const value=current(),window=value?.window,enabled=counting();
  if(!value||!window||!visible()||value.conflict||draft.reading()||draft.turning()){scanning.set(false);return;}
  const index=window.index;
  if(!index.stale&&value.note===value.baseline&&(!enabled||index.points!==undefined)){scanning.set(false);return;}
  const abort=new AbortController();
  scanning.set(true);
  async function derive(note:OpenNote){
   const reader=new HeadingReader();
   let points=0;
   for await(const part of api.bodyParts(note,abort.signal)){
    if(abort.signal.aborted)return;
    reader.push(part);
    if(enabled)points+=codePoints(part);
   }
   if(abort.signal.aborted||!alive||current()!==note)return;
   reader.push("",true);
   if(note.note===note.baseline){index.reader=reader;index.points=enabled?points:undefined;index.stale=false;}
   derived.set({note,reader,points:enabled?points:undefined});scanning.set(false);
  }
  const delay=setTimeout(()=>void derive(value).catch(()=>{if(alive&&!abort.signal.aborted)draft.problem.set(zh()?"无法补齐大纲":"Could not finish indexing");}),300);
  cleanup(()=>{clearTimeout(delay);abort.abort();});
 });
 effect(()=>{
  const value=current(),active=visible();
  untracked(()=>{cancel();if(!active||!value)opened.set(false);});
 });
 function stream(){
  const value=current();
  if(!value)return;
  const window=value.window,index=window?.index,ready=derived(),reader=index&&!index.stale&&value.note===value.baseline?index.reader:ready?.note===value?ready.reader:undefined;
  return {id:value.file.fileId,revision:value.file.revision,complete:!draft.reading(),catalog:value.note===value.baseline?value.catalog:undefined,points:value.note===value.baseline?value.points:undefined,start:window?.unit??0,before:!!window?.start,
   after:!!window&&window.end<window.size,headings:window?reader?.headings??[]:undefined,definitions:reader?.definitions};
 }
 function count(value:number){
  const note=current(),window=note?.window;
  if(draft.reading())return;
  if(!window)return value;
  const ready=derived();
  if(ready?.note===note)return ready?.points;
  return note.note===note.baseline&&!window.index.stale?window.index.points:undefined;
 }
 async function navigate(offset:number){
  const active=current(),window=active?.window;
  if(!active||draft.composing()||draft.reading()||draft.turning())return;
  if(window&&(offset<window.unit||offset>=window.unit+active.note.body.length)&&!await draft.move(offset))return;
  if(!alive||current()?.file.fileId!==active.file.fileId)return;
  show();
  requestAnimationFrame(()=>{
   if(alive&&visible()&&current()?.file.fileId===active.file.fileId)editor()?.navigate(offset-(current()?.window?.unit??0));
  });
 }
 function edge(side:"before"|"after",anchor:number){
  const value=current(),window=value?.window;
  if(!value||!window||draft.composing()||draft.reading())return;
  const at=side==="before"?Math.min(0,anchor-1):Math.max(value.note.body.length,anchor);
  void draft.move(Math.max(0,window.unit+at));
 }
 function status(){
  if(draft.reading())return (zh()?"只读 · 正在加载":"Read only · Loading")+(draft.progress()===null?"":" "+draft.progress()+"%");
  if(draft.turning())return zh()?"正在读取相邻段落":"Reading paragraphs";
  if(current()?.window)return zh()?"超大文档 · 分区只读，可查找定位":"Large document · Read-only ranges, search available";
  if(scanning()&&!draft.pending())return zh()?"正在补齐大纲":"Indexing headings";
  return "";
 }
 function find(){opened.set(true);requestAnimationFrame(()=>{if(alive&&opened())field?.focus();});}
 async function next(){
  const active=current(),needle=query();
  search?.abort();
  if(!active||!needle||draft.composing()||draft.reading())return;
  const abort=new AbortController();
  search=abort;result.set(zh()?"查找中":"Searching");
  try{
   const match=await findLiteral(api.bodyParts(active,abort.signal),needle,from,abort.signal,n=>result.set((zh()?"查找中 ":"Searching ")+Math.floor(n/1024)+"k"));
   if(abort.signal.aborted||current()!==active)return;
   if(match===undefined){result.set(zh()?"未找到":"No matches");return;}
   result.set(String(match+1));await navigate(match);
   if(alive&&query()===needle&&current()?.file.fileId===active.file.fileId)from=match+needle.length;
  }catch{if(!abort.signal.aborted)result.set(zh()?"查找失败":"Search failed");}
 }
 function close(){cancel();opened.set(false);}
 const size=()=>touch()?48:32;
 function bar(){
  return opened()&&<View class="flex-row items-center" style={{paddingHorizontal:12,gap:6}}>
   <Input ref={node=>field=node} value={query()} onChange={event=>{cancel();query.set(event.value);}} onSubmit={next}
    accessibilityLabel={zh()?"查找正文":"Find text"} placeholder={zh()?"查找正文":"Find text"} style={{flex:1,minWidth:0}}/>
   <Text role="status" style={{fontSize:12,color:theme()["text-secondary"]}}>{result()}</Text>
   <Button variant="icon" icon="reeflat-chevron-down" height={size()} width={size()} label={zh()?"下一处":"Find next"} disabled={!query()||draft.reading()} press={next}/>
   <Button variant="icon" icon="reeflat-close" height={size()} width={size()} label={zh()?"关闭查找":"Close search"} press={close}/>
  </View>;
 }
 return {bar,find,count,stream,navigate,edge,status};
}
