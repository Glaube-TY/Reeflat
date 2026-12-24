import {signal,cleanup} from "nsh";
import {isReeflatId} from "../../../../packages/contracts/src/index";
import {isDocumentIcon} from "../../../../sdk/plugin/document-icon.js";
import {translate} from "../../i18n/messages.mts";
import {validTopicFolder} from "../paths";
import {noteListPreferences,noteSortMenu} from "../summary-options";
import {SummaryList} from "../../../../apps/ui/SummaryList";
import type {SummaryPage} from "../../../../apps/ui/shared-controls";
import type {ViewProps} from "../../../../apps/ui/PluginView";
import type {Item} from "../../../../apps/ui/ShellControls";
import {NotesView} from "./main";
import {TopicFilters,cleanFilters,type Filters} from "./topic";

type Kind="recent"|"favorite"|"topic";
type Preferences=Filters&{count:number;sortBy:"updated"|"created"|"favorited";sortOrder:"desc"|"asc"};
type Row={fileId:string;title:string;icon:string|null;updated:string;created:string};
type Page={items:Row[];nextCursor:string|null;state:string;pending?:boolean};
const counts=[5,10,15,20,50];
export function RecentNotes(p:ViewProps){return DatedNotes(p,"recent");}
export function DatedNotes(p:ViewProps,kind:Kind){
 const mobile=!!p.openPrimary,favorite=kind==="favorite",topic=kind==="topic";
 const t=(key:string)=>translate(p.locale,"notes."+key);
 const defaults:Preferences={...cleanFilters(mobile&&topic?p.options:{}),count:5,sortBy:favorite?"favorited":"updated",sortOrder:"desc"};
 const fields:Preferences["sortBy"][]=favorite?["favorited","updated","created"]:["updated","created"];
 const preferences=signal(defaults),ready=signal(false),busy=signal(false);
 function parse(raw:unknown){
  const value=raw as Preferences;
  if(!fields.includes(value.sortBy)||!["asc","desc"].includes(value.sortOrder)||!favorite&&!counts.includes(value.count)||
    topic&&[value.folder,value.keyword,value.tag].some(field=>typeof field!=="string"))throw Error("invalid_preferences");
  return {...defaults,...value};
 }
 const settings=noteListPreferences(kind,parse,p.session.operation,preferences.set);
 const disabled=()=>busy()||!ready()||p.readOnly||!p.available;
 if(mobile&&topic)ready.set(true);
 else void settings.read().then(preferences.set,()=>preferences.set(defaults)).finally(()=>ready.set(true));
 cleanup(p.session.protect(settings.leave,settings.canLeave));
 async function choose(patch:Partial<Preferences>){
  if(disabled())return false;
  busy.set(true);
  try{return await settings.choose(preferences(),patch,p.readOnly,async()=>true);}
  catch{return false;}finally{busy.set(false);}
 }
 let filters:()=>void;
 function menu(){
  const items:Item[]=[],prefs=preferences();
  if(topic)items.push({label:t("filters"),disabled:disabled(),press:()=>filters()});
  if(!favorite)items.push({label:t("numberOfNotes"),children:counts.map(count=>({label:translate(p.locale,"notes.notes2",[count]),checked:count===prefs.count,disabled:disabled(),press:()=>choose({count})}))});
  const sort=noteSortMenu(p.locale,fields,prefs,disabled(),choose);
  items.push({label:sort.label,children:sort.children?.map((row,index)=>({label:row.label,checked:row.checked,disabled:row.disabled,press:row.run,divider:index===fields.length}))});
  return items;
 }
 const invalid=()=>topic&&!validTopicFolder(preferences().folder);
 const configured=()=>{const {folder,keyword,tag}=preferences();return !invalid()&&!!(folder||keyword||tag);};
 async function load(abort:AbortSignal):Promise<SummaryPage>{
  const {sortBy,sortOrder,count,keyword,folder,tag}=preferences();
  if(topic&&!configured())return {items:[]};
  const seen=new Set<string>();
  async function read(offset=0,cursor?:string,shown=0):Promise<SummaryPage>{
   abort.throwIfAborted();
   const page=await p.session.operation<Page>(favorite?"favorites-page":topic?"topic-page":"recent-page",{sortBy,sortOrder,
    ...(favorite?cursor?{cursor}:{}:{offset,count,...(cursor?{state:cursor}:{}),...(topic?{folder,keyword,tag}:{})})});
   abort.throwIfAborted();
   const token=favorite?page.nextCursor:page.state;
   if(!Array.isArray(page.items)||page.items.length>5||page.items.length<shown||!(favorite&&token===null)&&(typeof token!=="string"||!token||token.length>4096)||
     (favorite?!!token&&token===cursor:!!cursor&&token!==cursor)||topic&&typeof page.pending!=="boolean")throw Error("invalid_page");
   const items=page.items.slice(shown).map(row=>{
    if(!isReeflatId(row.fileId)||seen.has(row.fileId)||typeof row.title!=="string"||!isDocumentIcon(row.icon))throw Error("invalid_note");
    const entry={id:row.fileId,title:row.title,icon:row.icon};
    if(favorite)return entry;
    const date=new Date(sortBy==="created"?row.created:row.updated);
    if(!Number.isFinite(+date))throw Error("invalid_date");
    const detail=p.locale==="zh"?(date.getMonth()+1)+"月"+date.getDate()+"日":"Jan Feb Mar Apr May Jun Jul Aug Sep Oct Nov Dec".split(" ")[date.getMonth()]+" "+date.getDate();
    return {...entry,detail};
   });
   for(const item of items){if(seen.has(item.id))throw Error("invalid_note");seen.add(item.id);}
   const more=favorite?!!token:page.pending||page.items.length===5&&offset+5<count;
   return {items,next:more?()=>read(page.pending?offset:offset+5,token!,page.pending?page.items.length:0):undefined};
  }
  let page=await read();
  for(let step=0;mobile&&topic&&!page.items.length&&page.next&&step<3;step++)page=await page.next();
  return page;
 }
 const open=async(id:string)=>{await p.session.openDetail("main","open-source-note",{id},true);};
 return <SummaryList host={p} locale={p.locale} title={t(favorite?"favoriteNotes":topic?"topicNotes":"recentNotes")} icon={favorite?"reeflat-bookmark":topic?"reeflat-tag":"reeflat-notes"}
  visible={!!p.visible&&p.available&&ready()} mobile={mobile} openPrimary={p.openPrimary} scope={JSON.stringify(preferences())} version={String(p.contentRevision)}
  empty={t(favorite?mobile?"noFavoriteNotes":"rightClickANoteInTheDocumentTree":invalid()?"invalidTopicFolder":!topic?"noNotesYet":configured()?"noMatchingNotes":"setFiltersToShowNotes")}
  load={load} onOpen={open} menu={topic&&mobile?undefined:menu}
  controls={topic&&!mobile?()=><TopicFilters locale={p.locale} settings={preferences} save={choose} bind={open=>filters=open} disabled={disabled()}/>:undefined}
  renderPreview={(item,protect)=><NotesView {...p} compact={{id:item.id,protect,open}}/>}/>;
}
