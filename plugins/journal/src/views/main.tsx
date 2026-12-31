import {showChoices} from "../../../../apps/ui/FormRequests";
import {Text,Scroll,View,signal,effect,cleanup,untracked,computed,type ViewRef} from "nsh";
import {coldIndicator} from "../../../../apps/ui/shared-controls";
import {StreamList,streamWindow,type WindowRequest} from "../../../../apps/ui/StreamList";
import {Input} from "../../../../apps/ui/FormControls";
import {translate} from "../../i18n/messages.mts";
import {appearanceTokens as theme} from "../../../../apps/ui/native-appearance";
import {Button,Icon,ring} from "../../../../apps/ui/ShellControls";
import {Segments} from "../../../../apps/ui/SettingsControls";
import {ResizablePanelGroup,ResizablePanel} from "nsh/base";
import {splitterClass,splitterStyle} from "../../../../apps/ui/SharedControls";
import {allocate,sideWidth} from "../../../../apps/ui/view-resources";
import {dayLabel,monthStart,monthEnd,moveDay} from "../../../../apps/ui/date-grid";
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
 const mode=signal<ViewMode>("stream"),tool=signal<ToolMode|null>(null),filter=signal<Mood|null>(null);
 const writing=signal(false),search=signal(""),searchFocused=signal(false),query=signal(""),revision=signal(0);
 const retained=signal<Draft|null>(null),draftReady=signal(false),draftError=signal(false),moving=signal(false),notice=signal(""),protect=editorProtection();
 const cache=monthEntries(client),current=signal<ReturnType<typeof composer>|undefined>(undefined);
 const window=streamWindow<Entry,Page<Entry>>(entry=>entry.entryId),{page,busy:loading,error:readError}=window;
 const restoreRequests=new Map<string,string>(),restoring=signal(""),offsets=new Map<string,number>();
 let origin="",position=0,editorPosition=0,alive=true,readKey="",composing=false,returningFromDetail=false;
 let searchInput:ViewRef,reading:((index:number)=>void)|undefined,filterButton:ViewRef,moreButton:ViewRef,timer:ReturnType<typeof setTimeout>;
 const ctx:JournalContext={client,t,touch,get locale(){return p.locale;},get narrow(){return narrow();}};
 const active=()=>p.available&&p.visible!==false&&!writing(),writable=()=>!p.readOnly&&p.available&&draftReady()&&!retained();
 const stream=()=>!tool()&&mode()==="stream",overview=()=>!tool()&&mode()==="month",daily=()=>!tool()&&mode()==="day";
 const present=()=>tool()??mode(),key=()=>present()+":"+(tool()==="search"?query():day());
 const targetDay=()=>mode()==="stream"?today:day(),pending=()=>!!current()?.pending();
 const refresh=()=>revision.set(untracked(revision)+1);
 const token=()=>[p.contentRevision,revision(),month(),filter()].join(":");
 const monthPage=()=>{const value=cache.page();return value?.revision===token()?value:undefined;};
 const ready=()=>!!monthPage()&&!monthPage()!.failed;
 const inline=()=>stream()&&month()===monthStart(today)&&(ready()&&writable()||pending());
 const items=()=>monthPage()?.items??[],matches=(entry:Entry)=>!filter()||entry.mood===filter();
 const monthDates=computed(()=>groupEntries(items(),entry=>entry.day));
 const visibleDates=computed(()=>groupEntries(items().filter(matches).sort(latestFirst),entry=>entry.day));
 const counts=computed(()=>new Map(monthPage()?.groups??[]));
 const rows=computed(()=>{
  const sections:Entry[][]=[];
  for(const entry of window.rows()){
   if(!matches(entry))continue;
   const last=sections.at(-1);
   if(!tool()&&last&&last.length<3&&last[0].day===entry.day)last.push(entry);
   else sections.push([entry]);
  }
  return sections;
 });
 const empty=(value:number)=>emptyDay(value,month(),monthPage(),writable()&&!moving(),pending());
 const label=()=>calendarLabel(day(),p.locale==="zh");
 function message(text:string){notice.set(text);clearTimeout(timer);timer=setTimeout(()=>notice.set(""),3500);}
 function scroll(y:number){
  position=y;
  requestAnimationFrame(()=>{if(alive)reading?.(y);});
 }
 function choose(next:ViewMode,action:ToolMode|null=null){
  offsets.set(present(),position);tool.set(action);mode.set(next);scroll(offsets.get(present())??0);
 }
 function toggle(value:ToolMode){choose(mode(),tool()===value?null:value);}
 function select(value:number){
  day.set(value);
 }
 function navigate(value:number){select(value);scroll(0);}
 function changeMonth(value:number){navigate(value+Math.min(day()%100,monthEnd(value)%100)-1);}
 function calendarDay(value:number){
  select(value);
  if(overview()||stream()){
   const index=rows().findIndex(row=>row[0].day===value);
   if(stream()&&index>=0)scroll(index);
   else if(!overview()||!narrow()){choose("day");scroll(0);}
  }
 }
 const read=({cursor,signal}:WindowRequest)=>{
  if(tool()==="search")return client.find(query(),cursor,signal);
  const mood=filter()??undefined;
  const input=tool()==="trash"?{deleted:true}:tool()==="memories"?{anniversary:day()%10000,before:day()}:
   stream()?{from:10101,through:monthEnd(month()),mood}:{day:day(),mood};
  return client.entries(input,cursor,signal);
 };
 const cold=coldIndicator(()=>loading()&&!page());
 effect(()=>{
  const version=token();
  if(active()&&!tool())untracked(()=>void cache.read(month(),version,filter()));else cache.cancel();
 });
 effect(()=>{
  const scope=(stream()?month():key())+":"+filter(),enabled=active()&&(!overview()||narrow())&&(tool()!=="search"||!!query());
  token();
  untracked(()=>{
   if(!enabled){if(!p.available||!writing()&&p.visible!==false)window.reset();else window.cancel();return;}
   if(readKey!==scope)void window.start(read);
   else void window.refresh(read);
   readKey=scope;
  });
 });
 function step(back=false){
  if(!active()||loading())return;
  return back?window.previous():window.next();
 }
 const share=(entry:Entry)=>p.available&&entry.revision?p.assistant?.share({pluginKey:"journal",entityId:entry.entryId,title:dateInput(entry.day)+" "+t("journal.journal")})??Promise.resolve():Promise.resolve();
 function replace(value:Draft,recovered=false){
  current()?.dispose();
  current.set(composer({...ctx,get narrow(){return narrow();},get locale(){return p.locale;},get jot(){return !writing();},get targetDay(){return targetDay();},
   get showDate(){return stream()&&month()!==monthStart(today);},get readOnly(){return !writable();},
   onSaved:entry=>{
    if(daily()&&writing())select(entry.day);
    refresh();
   },onRemove:()=>{refresh();void reset();},onClose:()=>void back(),onExpand:enter,onShare:p.assistant?share:undefined},value,recovered));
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
 cleanup(()=>{alive=false;window.cancel();clearTimeout(timer);cache.cancel();current()?.dispose();protect(false);});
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
  return showChoices(origin,"journal-filter",168,close=><MoodPicker filter value={filter()} t={t} touch={touch} change={value=>{filter.set(value);close();}}/>);
 }
 function more(){
  return showChoices(moreButton,"journal-tools",204,close=>{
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
   <JournalCalendar ctx={ctx} overview day={day()} today={today} counts={counts()} mood={filter()} rows={visibleDates()} select={calendarDay} change={changeMonth} open={open} empty={empty} add={write}/>
   {narrow()&&<View class="flex-row items-center" style={{gap:5,marginTop:8}}>
    <Text style={title()}>{label().title}</Text><Text style={secondary()}>{"· "+label().weekday}</Text>
    {touch&&empty(day())&&<Button variant="icon" icon="reeflat-add" width={44} height={44} size={16} color={theme()["text-muted"]} label={t("journal.writeOnDate",[dayLabel(day(),p.locale)])} press={()=>{if(empty(day()))write(day());}}/>}
   </View>}
  </View>;
 }
 function feedback(text:string){return <Text role="status" style={{color:theme()["text-muted"],fontSize:13,padding:10}}>{text}</Text>;}
 function entries(rows:Entry[],date=false){
  return rows.map((entry,index)=><View style={{borderTopWidth:tool()&&(index>0||tool()==="memories")?1:0,borderColor:theme()["border-soft"]}}><EntryCard entry={entry} showDate={date} ctx={ctx} open={open}
   restore={tool()==="trash"?()=>void restore(entry):undefined} disabled={p.readOnly||!!restoring()} pending={restoring()!==entry.entryId&&restoreRequests.has(entry.entryId)}/></View>);
 }
 const spacing=()=>({width:"100%" as const,maxWidth:mode()==="stream"?900:720,alignSelf:"center" as const,paddingHorizontal:narrow()?12:20});
 function render(row:Entry[],index:number){
  const date=row[0].day;
  return <View style={spacing()}>
   {stream()||daily()?<DayCard day={date} ctx={ctx} today={today} first={!inline()&&!index} last={index===rows().length-1} timeline={stream()}
    items={row} all={row} open={open} write={stream()&&date!==today&&writable()&&!pending()?()=>write(date):undefined}/>:
    <>{tool()==="memories"&&<Text style={{...title(),paddingVertical:8}}>{t("journal.calendarYear",[Math.floor(date/10000)])}</Text>}{entries(row,!!tool())}</>}
  </View>;
 }
 function top(){
  return <View>
   <View style={spacing()}>{browse()}</View>
   {overview()&&overviewPanel()}
   <View style={{paddingVertical:8,...spacing()}}>
    {inline()?<DayCard day={today} ctx={ctx} today={today} first last={!rows().length} timeline all={monthDates().get(today)??[]} items={[]}
     open={open} jot={()=>current()?.jot(true)} jotMood={current()?.item().mood}/>:
     (ready()&&writable()||pending())&&(!tool()||pending())&&(!overview()||narrow()||pending())&&<View style={{marginBottom:daily()?0:12}}>{current()?.jot(false)}</View>}
    {window.back()&&<Button variant="text" height={bar} label={p.locale==="zh"?"上一组":"Previous entries"} disabled={loading()} press={()=>step(true)}/>}
   </View>
  </View>;
 }
 function bottom(){
  return <View style={{...spacing(),paddingBottom:24}}>
   {(!overview()||narrow())&&!rows().length&&!loading()&&!!page()&&!window.more()&&!window.back()&&!readError()&&
    feedback(t(filter()?"journal.noEntriesMatchTheMoodFilter":tool()==="search"?"journal.noMatchingEntries":tool()==="trash"?"journal.noDeletedEntries":tool()==="memories"?"journal.noPastEntriesOnThisDate":stream()?"journal.noEntriesThisMonth":"journal.noEntriesForThisDay"))}
   {(cold()||!tool()&&!monthPage())&&feedback(t(tool()==="search"?"journal.searching":"journal.loadingEntries"))}
   {!!readError()||!tool()&&monthPage()?.failed?<View class="flex-row items-center">{feedback(t("journal.readingIncomplete"))}<Button height={bar} label={t("journal.retry")} variant="text" press={refresh}/></View>:
    window.more()&&<Button variant="text" height={bar} label={t(stream()?"journal.loadEarlierEntries":"journal.moreEntries2")} disabled={loading()} press={()=>step()}/>}
  </View>;
 }
 function summary(){
  const days=counts().size,totals=[...counts().values()].flat(),total=totals.reduce((sum,[,count])=>sum+count,0);
  return <View style={{borderTopWidth:1,borderColor:theme()["border-soft"],marginTop:16,paddingTop:16,gap:8}}>
   <Text style={secondary()}>{total?t(days===1?total===1?"journal.monthSummaryOneDayOneEntry":"journal.monthSummaryOneDayManyEntries":total===1?"journal.monthSummaryManyDaysOneEntry":"journal.monthSummaryManyDaysManyEntries",[days,total]):t("journal.noEntriesThisMonth")}</Text>
   <View class="flex-row" style={{flexWrap:"wrap",gap:4}}>
    {moodOptions.map(value=>{const count=totals.reduce((sum,[key,count])=>sum+(key===value?count:0),0);return count?<MoodButton label={moodLabel(value,t)} count={count} value={value} active={filter()===value} touch={touch} change={()=>filter.set(filter()===value?null:value)}/>:null;})}
   </View>
  </View>;
 }
 return <View class="flex-1" style={{backgroundColor:theme().surface,overflow:"hidden"}} onLayout={event=>width.set(event.bounds.size.width)}>
  {writing()?<View class="flex-1" style={{paddingHorizontal:narrow()?12:20}}>{current()?.full()}</View>:<>
   {heading()}<ResizablePanelGroup class="flex-1" handleAccessibilityLabel="journal-sidebar" handleClass={splitterClass} handleStyle={splitterStyle()}>
    <ResizablePanel minSize={0} style={{backgroundColor:theme().canvas}}>
     <StreamList rows={rows()} identify={row=>row[0].entryId} render={render} estimatedItemSize={156} header={top} footer={bottom} enabled={active()}
      onStart={()=>void step(true)} onEnd={()=>void step()} bind={move=>reading=move} onVisible={id=>{window.mark(id);position=rows().findIndex(row=>row[0].entryId===id);}}/>
    </ResizablePanel>
    <ResizablePanel visible={!tool()&&!narrow()&&!overview()} fixed size={sidebar.width()} minSize={sidebar.min} maxSize={sidebar.max()}
     onResize={({size})=>void sidebar.commit(size)}>
     {!tool()&&!narrow()&&!overview()&&<Scroll smoothWheel class="flex-1"><View style={{padding:16}}>
      <JournalCalendar ctx={ctx} today={today} day={day()} counts={counts()} rows={monthDates()} select={calendarDay} change={changeMonth} open={open}/>
      {ready()&&summary()}
     </View></Scroll>}
    </ResizablePanel>
   </ResizablePanelGroup>
  </>}
  {!!notice()&&<View role="status" class="absolute" style={{top:60,right:16,padding:12,borderRadius:8,backgroundColor:theme().surface,borderWidth:1,borderColor:theme().border}}><Text style={{color:theme().text}}>{notice()}</Text></View>}
 </View>;
}
