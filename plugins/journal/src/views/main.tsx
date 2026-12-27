import {Text,Scroll,View,signal,effect,cleanup,untracked,computed,type ScrollRef,type ViewRef} from "nsh";
import {revalidation,coldIndicator} from "../../../../apps/ui/shared-controls";
import {Input} from "../../../../apps/ui/FormControls";
import {translate} from "../../i18n/messages.mts";
import {appearanceTokens as theme} from "../../../../apps/ui/native-appearance";
import {Button,Icon,ring} from "../../../../apps/ui/ShellControls";
import {Segments} from "../../../../apps/ui/SettingsControls";
import {SidebarSeparator} from "../../../../apps/ui/SharedControls";
import {allocate,sideWidth} from "../../../../apps/ui/view-resources";
import {anchored} from "../../../../apps/ui/DateControls";
import {dayLabel,monthStart,monthEnd,moveDay,moveMonth} from "../../../../apps/ui/date-grid";
import {editorProtection} from "../../../../apps/ui/view-host";
import type {ViewProps} from "../../../../apps/ui/PluginView";
import {composer,type JournalContext} from "../Composer";
import {DayCard,EntryCard,secondary,calendarLabel} from "../EntryPreview";
import {MoodButton,MoodPicker,MoodDot,moodLabel,moodOptions,latestEntryFirst} from "../MoodPicker";
import {JournalCalendar} from "../Calendar";
import {emptyDay,monthEntries} from "../month-entries";
import {dayNumber,dateInput} from "../dates.js";
import {blankEntry,draftFrom,isRejected,journalClient,type Draft,type Entry,type Mood,type Page,type Translate} from "../client";

const displayModes = {stream: "journal.timeline", day: "journal.day", month: "journal.month2"} as const;
type ViewMode = keyof typeof displayModes;
type ToolMode = 'search' | 'memories' | 'trash';
const noMonths: readonly number[] = [];
const latestFirst = (left: Entry, right: Entry) => right.day - left.day || latestEntryFirst(left, right);

function groupEntries(entries: Entry[], group: (entry: Entry) => number) {
 const groups = new Map<number, Entry[]>();
 for (const entry of entries) {
  const key = group(entry);
  const items = groups.get(key);
  if (items) items.push(entry);
  else groups.set(key, [entry]);
 }
 return groups;
}


const modes=Object.keys(displayModes) as ViewMode[];
export function JournalView(p:ViewProps){
 const client=journalClient(p.session.operation),touch=p.surface().mount!=="desktop",bar=touch?48:36;
 const t:Translate=(key,args)=>translate(p.locale,key,args),width=signal(0),narrow=computed(()=>width()<=680);
 const sidebar=sideWidth("journal-sidebar",308,260,420,.42,width),today=dayNumber(new Date()),day=signal(today),month=computed(()=>monthStart(day()));
 const mode=signal<ViewMode>("stream"),tool=signal<ToolMode|null>(null),filter=signal<Mood|null>(null),earlier=signal<number[]>([]);
 const writing=signal(false),search=signal(""),searchFocused=signal(false),query=signal(""),loading=signal(false),readError=signal(false),revision=signal(0);
 const retained=signal<Draft|null>(null),draftReady=signal(false),draftError=signal(false),moving=signal(false),notice=signal(""),protect=editorProtection();
 const cache=monthEntries(client),page=signal<Page<Entry>|undefined>(undefined),current=signal<ReturnType<typeof composer>|undefined>(undefined);
 const restoreRequests=new Map<string,string>(),restoring=signal(""),offsets=new Map<string,number>(),dates=new Map<number,ViewRef>();
 let generation=0,origin="",position=0,editorPosition=0,alive=true,readKey="",lastSaved="",composing=false,returningFromDetail=false;
 let searchInput:ViewRef,reading:ScrollRef,filterButton:ViewRef,moreButton:ViewRef,timer:ReturnType<typeof setTimeout>;
 const ctx:JournalContext={client,t,touch,get locale(){return p.locale;},get narrow(){return narrow();}};
 const active=()=>p.available&&p.visible!==false&&!writing(),writable=()=>!p.readOnly&&p.available&&draftReady()&&!retained();
 const stream=()=>!tool()&&mode()==="stream",overview=()=>!tool()&&mode()==="month",daily=()=>!tool()&&mode()==="day";
 const present=()=>tool()??mode(),key=()=>present()+":"+(tool()==="search"?query():day());
 const targetDay=()=>mode()==="stream"?today:day(),pending=()=>!!current()?.pending();
 const inline=()=>stream()&&month()===monthStart(today)&&(writable()||pending());
 const scope=()=>tool()?noMonths:stream()?[month(),...earlier()]:overview()||!narrow()?[month()]:noMonths;
 const refresh=()=>revision.set(untracked(revision)+1);
 const token=()=>p.contentRevision+":"+revision();
 const monthPage=()=>{const value=cache.pages().get(month());return value?.revision===token()?value:undefined;};
 const items=()=>monthPage()?.items??[],matches=(entry:Entry)=>!filter()||entry.mood===filter();
 const monthDates=computed(()=>groupEntries(items(),entry=>entry.day));
 const visibleDates=computed(()=>groupEntries(items().filter(matches).sort(latestFirst),entry=>entry.day));
 const streamRows=computed(()=>groupEntries(scope().flatMap(id=>cache.pages().get(id)?.items??[]).sort(latestFirst),entry=>entry.day));
 const historical=computed(()=>[...streamRows()].map(([date,all])=>({date,all,shown:all.filter(matches)})).filter(row=>row.shown.length&&(!inline()||row.date!==today)));
 const empty=(value:number)=>emptyDay(value,month(),monthPage(),writable()&&!moving(),pending());
 const label=()=>calendarLabel(day(),p.locale==="zh");
 function message(text:string){notice.set(text);clearTimeout(timer);timer=setTimeout(()=>notice.set(""),3500);}
 function scroll(y:number){
  position=y;
  requestAnimationFrame(()=>{if(alive)reading?.scrollTo({y,animated:false});});
 }
 function choose(next:ViewMode,action:ToolMode|null=null){
  offsets.set(present(),position);tool.set(action);mode.set(next);scroll(offsets.get(present())??0);
 }
 function toggle(value:ToolMode){choose(mode(),tool()===value?null:value);}
 function select(value:number){
  if(monthStart(value)!==month())earlier.set([]);
  day.set(value);
 }
 function navigate(value:number){select(value);scroll(0);}
 function changeMonth(value:number){navigate(value+Math.min(day()%100,monthEnd(value)%100)-1);}
 function calendarDay(value:number){
  select(value);
  if(overview()&&!narrow()){choose("day");return;}
  if(!stream())return;
  const node=dates.get(value);
  if(!node||!(inline()&&value===today||historical().some(item=>item.date===value))){choose("day");scroll(0);return;}
  void Promise.all([node.measure(),reading.measure()]).then(([from,to])=>{
   if(from&&to&&day()===value)scroll(Math.max(0,position+from.pagePosition.y-to.pagePosition.y-12));
  });
 }
 const read=(cursor?:string)=>tool()==="search"?client.find(query(),cursor):client.entries(tool()==="trash"?{deleted:true}:tool()==="memories"?{anniversary:day()%10000,before:day()}:{day:day()},cursor);
 const enqueue=revalidation(),cold=coldIndicator(()=>loading()&&!page());
 function load(more=false){
  const scope=key();
  return enqueue(scope,async()=>{if(scope===key()&&active())await fetchEntries(more);});
 }
 async function fetchEntries(more:boolean){
  const serial=++generation,previous=readKey===key()?page():undefined;
  readKey=key();loading.set(true);readError.set(false);
  if(!previous)page.set(undefined);
  try{
   const first=await read(more?previous?.nextCursor??undefined:undefined);
   if(serial!==generation)return;
   const result=more?{...first,items:[...previous?.items??[],...first.items]}:first;
   while(result.nextCursor&&(result.items.length<(previous?.items.length??0)||daily()&&lastSaved&&!result.items.some(row=>row.entryId===lastSaved))){
    const next=await read(result.nextCursor);
    if(serial!==generation)return;
    result.items.push(...next.items);result.nextCursor=next.nextCursor;
   }
   lastSaved="";page.set(result);
  }catch{if(serial===generation)readError.set(true);}finally{if(serial===generation)loading.set(false);}
 }
 effect(()=>{
  const months=scope(),version=token();
  if(active()&&months.length)untracked(()=>void cache.read(months,version));else cache.cancel();
 });
 effect(()=>{
  key();token();
  if(active()&&(tool()||daily())&&(tool()!=="search"||query()))untracked(()=>void load());
  else{generation++;loading.set(false);readError.set(false);if(!p.available||tool()==="search")page.set(undefined);}
 });
 const share=(entry:Entry)=>p.available&&entry.revision?p.assistant?.share({pluginKey:"journal",entityId:entry.entryId,title:dateInput(entry.day)+" "+t("journal.journal")})??Promise.resolve():Promise.resolve();
 function replace(value:Draft,recovered=false){
  current()?.dispose();
  current.set(composer({...ctx,get narrow(){return narrow();},get locale(){return p.locale;},get jot(){return !writing();},get targetDay(){return targetDay();},
   get showDate(){return stream()&&month()!==monthStart(today);},get readOnly(){return !writable();},
   onSaved:entry=>{
    if(daily()){lastSaved=entry.entryId;if(writing())select(entry.day);}
    cache.update(entry.entryId,{...entry,body:[...entry.body.slice(0,720)].slice(0,360).join("")});refresh();
   },onRemove:id=>{cache.update(id);refresh();void reset();},onClose:()=>void back(),onExpand:enter,onShare:p.assistant?share:undefined},value,recovered));
 }
 async function init(recover=false){
  if(moving())return;
  moving.set(true);
  try{
   const [blank,value]=recover?[undefined,retained()??await client.recoverDraft()??await client.readDraft()]:await Promise.all([blankEntry(today),retained()??client.readDraft()]);
   if(!alive)return;
   if(recover&&value){retained.set(null);select(value.day);replace(value,true);enter();}
   else{retained.set(value);replace(draftFrom(blank??await blankEntry(today)));}
   draftReady.set(true);draftError.set(false);
  }catch{draftError.set(true);message(t("journal.cannotReadTheDraft"));}
  finally{moving.set(false);}
 }
 function enter(){editorPosition=position;writing.set(true);}
 async function reset(){
  origin="";writing.set(false);current()?.dispose();current.set(undefined);scroll(editorPosition);
  try{replace(draftFrom(await blankEntry(today)));}
  catch{draftReady.set(false);draftError.set(true);}
 }
 async function back(){
  if(!writing())return false;
  if(moving())return true;
  moving.set(true);
  try{
   const result=await current()?.close();
   if(!result?.allowed)return true;
   if(result.retained)retained.set(result.retained);
   if(origin&&origin===current()?.item().entryId&&p.returnFromDetail){
    returningFromDetail=true;
    try{await p.returnFromDetail();if(!p.active)origin="";}
    finally{returningFromDetail=false;}
    return true;
   }
   await reset();
  }finally{moving.set(false);}
  return true;
 }
 async function open(entry?:Entry,value=day(),direct=""){
  if(moving()||!draftReady()||retained()||!entry&&!direct&&!writable())return false;
  moving.set(true);
  const snapshot=key();
  try{
   const result=await current()?.close();
   if(!result?.allowed)return false;
   if(result.retained){message(t("journal.saveYourJotOrExpandItFirst"));return false;}
   if(direct)await p.session.operation("open-source-entry",{id:direct});
   const source=direct||entry?await client.entry(direct||entry!.entryId):await blankEntry(value);
   if(!source)throw Error("not_found");
   if(!alive||key()!==snapshot)return false;
   const shown=current()?.item();
   if(direct&&writing()&&shown?.entryId===source.entryId&&shown.revision===source.revision&&shown.body===source.body){
    origin=direct;return true;
   }
   if(!direct&&!entry&&!stream())select(value);
   origin=direct;replace(draftFrom(source));enter();return true;
  }catch{message(t("journal.cannotOpenThisEntry"));return false;}
  finally{moving.set(false);}
 }
 const write=(date:number)=>{if(writable()&&!pending())void open(undefined,date);};
 const initialDraft=init();
 p.session.bind(async target=>{
  await initialDraft;
  if(target.detail){
   if(target.detail.operationKey!=="open-source-entry"||!await open(undefined,day(),target.detail.entityId))throw Error("navigation_unavailable");
  }else if(target.create&&!await open())throw Error("create_failed");
 },async()=>(!moving()||returningFromDetail)&&(!current()||(await current()!.close()).allowed),back,()=>!moving()&&!current());
 effect(()=>protect(!!current()?.dirty()));
 cleanup(()=>{alive=false;generation++;clearTimeout(timer);cache.cancel();current()?.dispose();protect(false);});
 async function restore(entry:Entry){
  if(restoring()||p.readOnly)return;
  restoring.set(entry.entryId);
  try{
   const prior=restoreRequests.get(entry.entryId),id=prior??await allocate();
   if(!prior){
    restoreRequests.set(entry.entryId,id);
    try{await client.restore(entry,id);}
    catch(cause){
     if(isRejected(cause)){restoreRequests.delete(entry.entryId);throw cause;}
     if((await client.outcome(id,entry))?.outcome!=="confirmed")throw cause;
    }
   }else{
    const result=await client.outcome(id,entry);
    if(result?.outcome==="rejected")restoreRequests.delete(entry.entryId);
    if(result?.outcome!=="confirmed")throw Error("unconfirmed");
   }
   restoreRequests.delete(entry.entryId);message(t("journal.restoredToItsOriginalDate"));refresh();
  }catch{message(t("journal.couldNotConfirmTheRestore"));}
  finally{restoring.set("");}
 }
 function moods(origin:ViewRef){
  return anchored(origin,"journal-filter",168,close=><MoodPicker filter value={filter()} t={t} touch={touch} change={value=>{filter.set(value);close();}}/>);
 }
 function more(){
  return anchored(moreButton,"journal-tools",204,close=>{
   let filterOrigin:ViewRef;
   return <>
    <Button alignStart bind={node=>filterOrigin=node} height={bar} variant="ghost" icon="reeflat-filter" label={t("journal.filterByMood")} press={()=>moods(filterOrigin)}/>
    <Button alignStart height={bar} variant="ghost" selected={tool()==="memories"} icon="reeflat-bookmark" label={t("journal.onThisDay")} press={()=>{close();toggle("memories");}}/>
    <Button alignStart height={bar} variant="ghost" selected={tool()==="trash"} icon="reeflat-delete" label={t("journal.recentlyDeleted")} press={()=>{close();toggle("trash");}}/>
   </>;
  });
 }
 function heading(){
  return <View class="flex-row items-center" style={{gap:4,paddingVertical:narrow()?4:8,paddingHorizontal:narrow()?8:16,borderBottomWidth:1,borderColor:theme()["border-soft"],flexWrap:"wrap"}}>
   <Segments touch={touch} options={modes.map(value=>t(displayModes[value]))} selected={tool()?-1:modes.indexOf(mode())} change={index=>choose(modes[index])}/>
   <Button height={bar} color={theme()["text-secondary"]} variant="ghost" label={t("journal.today2")} press={()=>{choose(mode());navigate(dayNumber(new Date()));}}/>
   <View style={{flex:1}}/>
   {!narrow()&&<Button variant="icon" icon="reeflat-filter" height={bar} width={bar} label={t("journal.filterByMood")} bind={node=>filterButton=node} press={()=>moods(filterButton)}/>}
   <Button variant="icon" icon="reeflat-search" height={bar} width={bar} selected={tool()==="search"} label={t("journal.searchJournal")} press={()=>toggle("search")}/>
   {narrow()?<Button variant="icon" icon="reeflat-more" height={bar} width={bar} label={t("journal.moreJournalActions")} bind={node=>moreButton=node} press={more}/>:<>
    <Button variant="icon" icon="reeflat-bookmark" height={bar} width={bar} selected={tool()==="memories"} label={t("journal.onThisDay")} press={()=>toggle("memories")}/>
    <Button variant="icon" icon="reeflat-delete" height={bar} width={bar} selected={tool()==="trash"} label={t("journal.recentlyDeleted")} press={()=>toggle("trash")}/>
   </>}
  </View>;
 }
 function find(){if(!composing&&search().trim()){if(query()===search().trim())refresh();else query.set(search().trim());}}
 const title=()=>({fontSize:16,fontWeight:600 as const,color:theme().text});
 const headingStyle=()=>({...title(),fontSize:24});
 function browse(){
  return <View style={{gap:8}}>
   {!!retained()&&<View class="flex-row" style={{marginTop:12}}><Button selected icon="reeflat-undo" height={bar} variant="ghost" label={t("journal.restoreDraft")} disabled={p.readOnly} press={()=>init(true)}/></View>}
   {draftError()&&<View class="flex-row items-center"><Text style={{color:theme().danger}}>{t("journal.cannotReadTheDraft")}</Text>
    <Button variant="text" height={bar} label={t("journal.retry")} press={()=>init(true)}/></View>}
   {tool()==="search"&&<View class="flex-row items-center" style={{gap:6,paddingTop:20}}>
    <View class="flex-row items-center" style={{flex:1,height:bar,borderWidth:1,borderRadius:6,borderColor:searchFocused()?theme().accent:theme()["input-border"],backgroundColor:theme()["input-bg"]}}>
     <Input variant="joined" ref={node=>{searchInput=node;requestAnimationFrame(()=>node?.focus());}} onFocus={()=>searchFocused.set(true)} onBlur={()=>searchFocused.set(false)} accessibilityLabel={t("journal.findInEntries")} value={search()} maxLength={160} placeholder={t("journal.searchEntries")}
     onChange={e=>{search.set(e.value);if(!e.value)query.set("");}} onCompositionChange={e=>{composing=e.composing;}} submitBehavior="submit" onSubmit={find}
     style={{height:bar-2,flex:1,fontSize:14,paddingHorizontal:10,placeholderColor:theme()["text-muted"],color:theme().text}}/>
     {!!search()&&<Button variant="icon" size={14} width={touch?44:30} height={bar-2} label={p.locale==="zh"?"清除搜索":"Clear search"} icon="reeflat-close" press={()=>{search.set("");query.set("");searchInput.focus();}}/>}
    </View>
    <Button variant="icon" icon="reeflat-search" height={bar} width={bar} label={t("journal.search")} disabled={!search().trim()} press={find}/>
   </View>}
   {(tool()==="memories"||tool()==="trash")&&<View style={{gap:6,paddingTop:20}}>
    <Text style={headingStyle()}>{t(tool()==="trash"?"journal.recentlyDeleted":"journal.onThisDay")}</Text>
    {tool()==="memories"&&<Text style={secondary()}>{label().title}</Text>}
   </View>}
   {!!filter()&&<View role="button" focusable focusVisibleStyle={ring()} accessibilityLabel={t("journal.clearMoodFilter")} class="flex-row items-center" onPress={()=>filter.set(null)}
    style={{alignSelf:"flex-start",paddingHorizontal:8,gap:5,height:touch?44:32,marginTop:12,backgroundColor:theme()["accent-soft"],borderRadius:6,borderColor:theme().accent,borderWidth:1}}>
    <MoodDot mood={filter()}/><Text style={{color:theme().accent,fontSize:13}}>{moodLabel(filter()!,t)}</Text><Icon name="reeflat-close" color={theme().accent} size={14}/>
   </View>}
   {daily()&&<View class="flex-row items-end" style={{marginTop:20,marginBottom:12,gap:6}}>
    <View style={{flex:1,gap:4}}><Text style={headingStyle()}>{label().title}</Text><Text style={secondary()}>{t("journal.calendarYear",[Math.floor(day()/10000)])+" · "+label().weekday}</Text></View>
    {narrow()&&<Button variant="icon" height={bar} width={bar} icon="reeflat-calendar" label={t("journal.chooseDate")} press={()=>choose("month")}/>}
    {[-1,1].map(delta=><Button variant="icon" height={bar} width={bar} icon={delta<0?"reeflat-chevron-left":"reeflat-chevron-right"} label={t(delta<0?"journal.previousDay":"journal.nextDay")}
     disabled={!moveDay(day(),delta)} press={()=>{const next=moveDay(day(),delta);if(next)navigate(next);}}/>)}
   </View>}
  </View>;
 }
 function overviewPanel(){
  return <View style={{paddingHorizontal:narrow()?12:24,paddingTop:narrow()?4:20}}>
   <JournalCalendar ctx={ctx} overview day={day()} today={today} rows={visibleDates()} select={calendarDay} change={changeMonth} open={open} empty={empty} add={write}/>
   {narrow()&&<View class="flex-row items-center" style={{gap:5,marginTop:8}}>
    <Text style={title()}>{label().title}</Text><Text style={secondary()}>{"· "+label().weekday}</Text>
    {touch&&empty(day())&&<Button variant="icon" icon="reeflat-add" width={44} height={44} size={16} color={theme()["text-muted"]} label={t("journal.writeOnDate",[dayLabel(day(),p.locale)])} press={()=>{if(empty(day()))write(day());}}/>}
   </View>}
  </View>;
 }
 const lastMonth=()=>earlier().at(-1)??month(),previous=()=>moveMonth(lastMonth(),-1),lastPage=()=>cache.pages().get(lastMonth());
 function feedback(text:string){return <Text role="status" style={{color:theme()["text-muted"],fontSize:13,padding:10}}>{text}</Text>;}
 function entries(rows:Entry[],date=false){
  return rows.map((entry,index)=><View style={{borderTopWidth:tool()&&(index>0||tool()==="memories")?1:0,borderColor:theme()["border-soft"]}}><EntryCard entry={entry} showDate={date} ctx={ctx} open={open}
   restore={tool()==="trash"?()=>void restore(entry):undefined} disabled={p.readOnly||!!restoring()} pending={restoring()!==entry.entryId&&restoreRequests.has(entry.entryId)}/></View>);
 }
 function results(){
  const list=(page()?.items??[]).filter(matches);
  if(!list.length&&!loading()&&page()&&!page()?.nextCursor&&!readError())return feedback(t(filter()?"journal.noEntriesMatchTheMoodFilter":tool()==="search"?"journal.noMatchingEntries":tool()==="trash"?"journal.noDeletedEntries":tool()==="memories"?"journal.noPastEntriesOnThisDate":"journal.noEntriesForThisDay"));
  if(tool()==="memories")return [...groupEntries(list.sort(latestFirst),entry=>Math.floor(entry.day/10000))].map(([year,group])=><View style={{marginTop:20}}><Text style={{...title(),paddingBottom:8}}>{t("journal.calendarYear",[year])}</Text>{entries(group)}</View>);
  if(daily())return list.length?<DayCard day={day()} ctx={ctx} today={today} all={page()!.items} items={list.sort((a,b)=>latestEntryFirst(b,a))} open={open}/>:null;
  return entries(list,true);
 }
 const spacing=()=>({width:"100%" as const,maxWidth:mode()==="stream"?900:720,alignSelf:"center" as const});
 function feed(){
  return <View style={{paddingVertical:8,paddingBottom:24,...spacing()}}>
   {inline()?<DayCard day={today} ctx={ctx} today={today} first last={!historical().length} timeline all={streamRows().get(today)??[]} items={(streamRows().get(today)??[]).filter(matches)}
    bind={node=>dates.set(today,node)} open={open} jot={()=>current()?.jot(true)} jotMood={current()?.item().mood}/>:
    (writable()||pending())&&(!tool()||pending())&&(!overview()||narrow()||pending())&&<View style={{marginBottom:daily()?0:12}}>{current()?.jot(false)}</View>}
   {stream()&&<>
    {historical().map(({date,all,shown},index)=><DayCard day={date} today={today} items={shown} all={all} timeline ctx={ctx} first={!inline()&&!index} last={index===historical().length-1}
     bind={node=>dates.set(date,node)} open={open} write={date!==today&&writable()&&!pending()?()=>write(date):undefined}/>)}
    {!!monthPage()&&!monthPage()!.cursor&&!monthPage()!.failed&&!historical().length&&(!inline()||filter()&&!streamRows().get(today)?.some(matches))&&feedback(t(filter()?"journal.noEntriesMatchTheMoodFilter":"journal.noEntriesThisMonth"))}
    {!!previous()&&!!lastPage()&&!lastPage()!.cursor&&!lastPage()!.failed&&<Button alignStart variant="text" fontSize={13} color={theme()["text-muted"]} height={bar}
     label={t(earlier().length?"journal.loadEarlierEntries":"journal.viewPreviousMonth")} press={()=>earlier.set([...earlier(),monthStart(previous()!)])}/>}
   </>}
   {overview()&&narrow()&&<>{entries(visibleDates().get(day())??[])}
    {!!monthPage()&&!monthPage()!.cursor&&!monthPage()!.failed&&!visibleDates().get(day())&&feedback(t(filter()?"journal.noEntriesMatchTheMoodFilter":"journal.noEntriesForThisDay"))}</>}
   {(daily()||!!tool())&&<>{results()}{!!page()?.nextCursor&&<Button variant="text" height={bar} label={t("journal.moreEntries2")} disabled={loading()} press={()=>load(true)}/>}</>}
   {(cold()||(stream()||overview())&&(!lastPage()||lastPage()?.cursor)&&!lastPage()?.failed)&&feedback(t(tool()==="search"?"journal.searching":"journal.loadingEntries"))}
   {(readError()||scope().some(value=>cache.pages().get(value)?.failed))&&<View class="flex-row items-center">{feedback(t("journal.readingIncomplete"))}<Button height={bar} label={t("journal.retry")} variant="text" press={refresh}/></View>}
  </View>;
 }
 function summary(){
  const days=monthDates().size,total=items().length;
  return <View style={{borderTopWidth:1,borderColor:theme()["border-soft"],marginTop:16,paddingTop:16,gap:8}}>
   <Text style={secondary()}>{total?t(days===1?total===1?"journal.monthSummaryOneDayOneEntry":"journal.monthSummaryOneDayManyEntries":total===1?"journal.monthSummaryManyDaysOneEntry":"journal.monthSummaryManyDaysManyEntries",[days,total]):t("journal.noEntriesThisMonth")}</Text>
   <View class="flex-row" style={{flexWrap:"wrap",gap:4}}>
    {moodOptions.map(value=>{const count=items().filter(item=>item.mood===value).length;return count?<MoodButton label={moodLabel(value,t)} count={count} value={value} active={filter()===value} touch={touch} change={()=>filter.set(filter()===value?null:value)}/>:null;})}
   </View>
  </View>;
 }
 return <View class="flex-1" style={{backgroundColor:theme().surface,overflow:"hidden"}} onLayout={event=>width.set(event.bounds.size.width)}>
  {writing()?<View class="flex-1" style={{paddingHorizontal:narrow()?12:20}}>{current()?.full()}</View>:<>
   {heading()}<View class="flex-row flex-1">
    <Scroll style={{flex:1,backgroundColor:theme().canvas}} ref={node=>reading=node} onScroll={event=>{position=event.offset.y;}}>
     <View style={{paddingHorizontal:narrow()?12:20}}><View style={spacing()}>{browse()}</View></View>
     {overview()&&overviewPanel()}
     <View style={{paddingHorizontal:narrow()?12:20}}>{feed()}</View>
    </Scroll>
    {!tool()&&!narrow()&&!overview()&&<View style={{width:sidebar.width(),borderLeftWidth:1,borderColor:theme()["border-soft"]}}>
     <Scroll class="flex-1"><View style={{padding:16}}>
      <JournalCalendar ctx={ctx} today={today} day={day()} rows={monthDates()} select={calendarDay} change={changeMonth} open={open}/>
      {!!monthPage()&&!monthPage()!.cursor&&!monthPage()!.failed&&summary()}
     </View></Scroll>
     <View class="absolute" style={{left:-4,top:0,bottom:0,width:8,flexDirection:"row"}}><SidebarSeparator name="journal-sidebar" edge="start" container={width()} width={sidebar.width()} min={260} max={420} onResize={sidebar.resize} onCommit={sidebar.commit}/></View>
    </View>}
   </View>
  </>}
  {!!notice()&&<View role="status" class="absolute" style={{top:60,right:16,padding:12,borderRadius:8,backgroundColor:theme().surface,borderWidth:1,borderColor:theme().border}}><Text style={{color:theme().text}}>{notice()}</Text></View>}
 </View>;
}
