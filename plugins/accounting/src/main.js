import {translate} from '../i18n/messages.mts';
import {deleteFile,fileWriteOutcome,fileWriteState,listFiles,pendingFileWrites,readConfiguration,readTextFile,
 registerOperation,registerSettings,registerView,rejectOperation,writeTextFile} from '@reeflat/plugin';
import {boundedMoney,boundedText,categoriesFor,idKey,monthRange,nextBill,postings,validDay} from './model';
import {accountValues,assess,balanceThrough,budgetValues,entryValues,scheduleValues} from './rules';
import {groups,readImportedRecords,recordKinds} from './imported-records';

const invalid=()=>rejectOperation('invalid_argument');
const conflict=()=>rejectOperation('conflict');
const json='application/json';
let cache,loading;

function operation(name,handler){
 registerOperation(name,async input=>{
  try{return await handler(input);}
  catch(error){
   const code=error?.code??error?.message;
   if(typeof code==='string'&&/^[a-z][a-z_]{1,63}$/.test(code))rejectOperation(code);
   throw error;
  }
 });
}

async function ledger(){
 const page=await listFiles({limit:20});
 if(page.conflictCount)conflict();
 if(page.state===cache?.state)return cache;
 if(page.state===loading?.state)return loading.task;
 const request={state:page.state,task:loadLedger(page,cache?.files)};
 loading=request;
 try{
  const result=await request.task;
  if(loading===request)cache=result;
  return result;
 }finally{if(loading===request)loading=undefined;}
}

async function loadLedger(page,prior){
 const state=page.state, files=new Map();
 for(;;){
  if(page.state!==state||page.conflictCount)conflict();
  for(const metadata of page.items){
   const {fileId,versionId,revision,path,mime}=metadata;
   const imported=path==='imports/'+fileId+'.json'&&mime===json;
   const group=imported?'imports':groups.find(name=>path===name+'/'+fileId+'.json'&&mime===json);
   if(!group||files.has(fileId))invalid();
   let values;
   const previous=prior?.get(fileId);
   if(previous?.versionId===versionId)values=previous.values;
   else if(imported)values=await readImportedRecords(metadata);
   else{
    const file=await readTextFile(fileId,{revision});
    if(file.versionId!==versionId)conflict();
    try{values=JSON.parse(file.text);}catch{invalid();}
    if(!values||typeof values!=='object'||Array.isArray(values))invalid();
   }
   files.set(fileId,{group,versionId,revision,values});
  }
  if(!page.nextCursor)break;
  page=await listFiles({limit:20,cursor:page.nextCursor});
 }
 return project(files,state);
}

function project(files,state){
 const data=Object.fromEntries(groups.map(group=>[group,new Map()]));
 const ids=new Set(),origins=new Set(),locations=new Map();
 for(const [fileId,file] of files)if(file.group==='imports'){
  for(const group of groups)for(const row of file.values[group]){
   const id=row[recordKinds[group]],origin=row.origin;
   if(ids.has(id)||files.get(id)?.group==='imports'||origin&&origins.has(group+':'+origin))invalid();
   ids.add(id);
   if(origin)origins.add(group+':'+origin);
   locations.set(id,{group,importId:fileId,revision:0});
   data[group].set(id,{row,versionId:file.versionId,revision:1,origin});
  }
 }
 for(const [id,{group,versionId,revision,values:row}] of files)if(group!=='imports'){
  const base=data[group].get(id),location=locations.get(id);
  if(location?.group!==group&&ids.has(id)||row.importId!==location?.importId||row.removed&&!location)invalid();
  ids.add(id);
  locations.set(id,{group,importId:location?.importId,revision});
  data[group].set(id,{row,versionId,revision:revision+(base?1:0),origin:base?.origin});
 }
 const accounts=new Map(),entries=new Map(),budgets=new Map(),schedules=new Map();
 for(const group of groups){
  const target={accounts,entries,budgets,schedules}[group];
  for(const [id,{row,versionId,revision,origin}] of data[group]){
   if(row.removed)continue;
   const values=group==='accounts'?accountValues(row):group==='entries'?entryValues(row,accounts):
    group==='budgets'?budgetValues(row):scheduleValues(row,accounts);
   if(row.currency!==values.currency)invalid();
   target.set(id,{...values,[recordKinds[group]]:id,revision,versionId,...(origin?{origin}:{})});
  }
 }
 const {posted,refunds,occurrences}=assess(accounts,entries,schedules,budgets);
 for(const [id,account] of accounts)accounts.set(id,{...account,postedMinor:Number(posted.get(id)??0n)});
 return {state,files,ids,locations,accounts,entries,budgets,schedules,refunds,occurrences,
  sortedEntries:[...entries.values()].sort((left,right)=>right.day.localeCompare(left.day)||right.entryId.localeCompare(left.entryId))};
}

function paginate(items,cursor,state,scope,limit){
 let offset=0;
 if(cursor){
  let value;
  try{value=JSON.parse(cursor);}catch{invalid();}
  if(!value||value.state!==state||value.scope!==scope)conflict();
  if(!Number.isSafeInteger(value.offset)||value.offset<1||value.offset>=items.length)invalid();
  offset=value.offset;
 }
 const rows=[];
 let length=0;
 for(const item of items.slice(offset,offset+limit)){
  length+=JSON.stringify(item).length;
  if(rows.length&&length>4000)break;
  rows.push(item);
 }
 const next=offset+rows.length;
 return {items:rows,totalCount:items.length,state,nextCursor:next<items.length?JSON.stringify({state,scope,offset:next}):null};
}

operation('accounts',async ({cursor})=>{
 const {accounts,state}=await ledger();
 return paginate([...accounts.values()],cursor,state,'accounts',16);
});

function entryBoundary(entries,day,inclusive){
 let low=0,high=entries.length;
 while(low<high){
  const mid=Math.floor((low+high)/2),candidate=entries[mid].day;
  if(candidate>day||!inclusive&&candidate===day)low=mid+1;
  else high=mid;
 }
 return low;
}

operation('entries',async ({month,fromDay,untilDay,accountId,category,kind,cursor})=>{
 const span=month===undefined?null:monthRange(month);
 if(month!==undefined&&!span||accountId!==undefined&&!idKey(accountId)||
    kind!==undefined&&!['expense','income','transfer','adjustment','refund'].includes(kind)||
    category!==undefined&&!boundedText(category,64)||fromDay!==undefined&&!validDay(fromDay)||
    untilDay!==undefined&&!validDay(untilDay)||fromDay&&untilDay&&fromDay>untilDay)invalid();
 const {state,sortedEntries}=await ledger();
 const start=Math.max(span?entryBoundary(sortedEntries,span[1],false):0,untilDay?entryBoundary(sortedEntries,untilDay,true):0);
 const end=Math.min(span?entryBoundary(sortedEntries,span[0],false):sortedEntries.length,fromDay?entryBoundary(sortedEntries,fromDay,false):sortedEntries.length);
 const matching=sortedEntries.slice(start,end).filter(row=>(!accountId||row.accountId===accountId||row.targetId===accountId)&&
  (!kind||row.kind===kind)&&(!category||categoriesFor(row).some(part=>part.category===category)));
 return paginate(matching,cursor,state,JSON.stringify([month,fromDay,untilDay,accountId,category,kind]),8);
});

function current(rows,id,{expectedRevision,expectedVersionId}){
 if(!idKey(id)||!Number.isSafeInteger(expectedRevision)||expectedRevision<0||
    (expectedRevision===0?expectedVersionId!==undefined:!idKey(expectedVersionId)))invalid();
 const existing=rows.get(id);
 if(expectedRevision===0?existing:existing?.revision!==expectedRevision||existing.versionId!==expectedVersionId)conflict();
 return existing;
}

function publicOutcome(result){
 return {outcome:result.status==='committed'?'confirmed':result.status==='superseded'?'rejected':'unknown',
  ...(result.fileId?{entityId:result.fileId}:{})};
}

async function save(group,view,id,{requestId,expectedRevision},values){
 if(!idKey(requestId))invalid();
 const original=await fileWriteOutcome(requestId);
 if(original.status!=='unknown'||original.fileId)rejectOperation('plugin_outcome_unknown');
 const location=view.locations.get(id);
 if(expectedRevision===0&&view.ids.has(id))conflict();
 const request={fileId:id,requestId,expectedRevision:location?.revision??0,expectedState:view.state};
 const result=values===null&&!location?.importId?await deleteFile(request):await writeTextFile({
  ...request,fileExtension:'json',mime:json,...(request.expectedRevision===0?{path:group+'/'+id+'.json'}:{}),
  text:JSON.stringify({...values,...(values===null?{removed:true}:{}),...(location?.importId?{importId:location.importId}:{})}),
 });
 if(result.status!=='committed'||result.fileId!==id||result.requestId!==requestId)rejectOperation('plugin_outcome_unknown');
 return publicOutcome(result);
}

operation('save-account',async input=>{
 const view=await ledger(),previous=current(view.accounts,input.accountId,input);
 const values=accountValues({...input,statement:previous?.statement});
 if(previous&&(previous.currency!==values.currency||previous.openingMinor!==values.openingMinor)||!previous&&values.archived)invalid();
 const accounts=new Map(view.accounts).set(input.accountId,values);
 assess(accounts,view.entries,view.schedules,view.budgets);
 return save('accounts',view,input.accountId,input,values);
});

operation('statement-balance',async ({accountId,day})=>{
 const view=await ledger(),account=view.accounts.get(accountId);
 if(!account||!validDay(day))invalid();
 return {balanceMinor:balanceThrough(accountId,account,view.entries.values(),day).toString(),currency:account.currency};
});
operation('reconcile',async input=>{
 const view=await ledger(),previous=current(view.accounts,input.accountId,input);
 if(!previous||input.undo&&(!previous.statement||input.day!==undefined||input.amountMinor!==undefined))invalid();
 const {accountId,day,amountMinor}=input;
 if(!input.undo&&(!validDay(day)||!boundedMoney(amountMinor)||previous.statement&&day<previous.statement.day))invalid();
 if(!input.undo&&balanceThrough(accountId,previous,view.entries.values(),day)!==BigInt(amountMinor))
  return {outcome:'rejected',reason:'statement_mismatch'};
 const values=accountValues({...previous,statement:input.undo?undefined:{day,amountMinor}});
 return save('accounts',view,accountId,input,values);
});

function writeEntry(view,input,remove=false,occurrence){
 const {accounts,entries}=view;
 const previous=current(entries,input.entryId,input);
 if(remove&&!previous)invalid();
 const next=remove?null:entryValues({...input,targetId:input.targetId??null,category:input.category??null,
  memo:input.memo??null,occurrence:occurrence??previous?.occurrence},accounts);
 if(previous?.refundOf&&next&&next.refundOf!==previous.refundOf)invalid();
 for(const entry of [previous,next])if(entry)for(const [id] of postings(entry)){
  const account=accounts.get(id);
  if(account.statement&&entry.day<=account.statement.day)return {outcome:'rejected',reason:'statement_locked'};
  if(next===entry&&account.archived)invalid();
 }
 const candidate=new Map(entries);
 if(next)candidate.set(input.entryId,next);
 else candidate.delete(input.entryId);
 assess(accounts,candidate,view.schedules,view.budgets);
 return save('entries',view,input.entryId,input,next);
}

operation('save-entry',async input=>writeEntry(await ledger(),input));
operation('remove-entry',async input=>writeEntry(await ledger(),input,true));
operation('refund-balance',async ({entryId,except})=>{
 const view=await ledger(),entry=view.entries.get(entryId);
 if(entry?.kind!=='expense')invalid();
 const left=new Map(view.refunds.get(entryId));
 const prior=except?view.entries.get(except):undefined;
 if(prior?.refundOf===entryId)for(const {category,amountMinor} of categoriesFor(prior))
  left.set(category,(left.get(category)??0)-amountMinor);
 return categoriesFor(entry).map(({category,amountMinor})=>({category,amountMinor:amountMinor-(left.get(category)??0)}));
});

operation('budgets',async ({month,cursor})=>{
 if(month!==undefined&&!monthRange(month))invalid();
 const {state,budgets}=await ledger();
 return paginate([...budgets.values()].filter(row=>!month||row.month===month),cursor,state,month??'budgets',20);
});
operation('save-budget',async input=>{
 const view=await ledger(),previous=current(view.budgets,input.budgetId,input);
 if(input.remove&&!previous)invalid();
 const budgets=new Map(view.budgets);
 const values=input.remove?null:budgetValues({...input,category:input.category??null});
 if(values)budgets.set(input.budgetId,values);
 else budgets.delete(input.budgetId);
 assess(view.accounts,view.entries,view.schedules,budgets);
 return save('budgets',view,input.budgetId,input,values);
});

operation('schedules',async ({cursor})=>{
 const {state,schedules,occurrences}=await ledger();
 return paginate([...schedules.values()].map(row=>{
  const registered=occurrences.get(row.scheduleId)??new Set();
  return {...row,hasHistory:registered.size>0,nextDay:nextBill(row,registered)};
 }),cursor,state,'schedules',12);
});
operation('save-schedule',async input=>{
 const view=await ledger(),previous=current(view.schedules,input.scheduleId,input);
 if(input.remove){
  if(!previous||view.occurrences.get(input.scheduleId)?.size)invalid();
  return save('schedules',view,input.scheduleId,input,null);
 }
 const values=scheduleValues({...input,targetId:input.targetId??null,category:input.category??null},view.accounts);
 if(previous&&view.occurrences.get(input.scheduleId)?.size&&(previous.day!==values.day||previous.frequency!==values.frequency))invalid();
 assess(view.accounts,view.entries,new Map(view.schedules).set(input.scheduleId,values),view.budgets);
 return save('schedules',view,input.scheduleId,input,values);
});
operation('post-schedule',async input=>{
 const view=await ledger(),schedule=current(view.schedules,input.scheduleId,input);
 const next=schedule&&nextBill(schedule,view.occurrences.get(input.scheduleId)??new Set());
 if(!next||next!==input.day||!idKey(input.entryId))conflict();
 return writeEntry(view,{...schedule,entryId:input.entryId,requestId:input.requestId,expectedRevision:0,
  day:input.postingDay??next,memo:schedule.name},false,{scheduleId:input.scheduleId,day:next});
});

operation('calendar-items',async ({fromDay,untilDay,locale,cursor})=>{
 if(!validDay(fromDay)||!validDay(untilDay)||fromDay>=untilDay||Date.parse(untilDay)-Date.parse(fromDay)>372*86400000)invalid();
 if(!(await readConfiguration()).values.calendar_summary)return {items:[],nextCursor:null};
 const {state,sortedEntries}=await ledger(),counts=new Map();
 const start=entryBoundary(sortedEntries,untilDay,false),end=entryBoundary(sortedEntries,fromDay,false);
 for(let i=start;i<end;i++){
  const day=sortedEntries[i].day;counts.set(day,(counts.get(day)??0)+1);
 }
 const items=[...counts].sort(([left],[right])=>left.localeCompare(right)).map(([day,count])=>({
  id:day,start:day,title:translate(locale, count===1 ? "accounting.calendarEntryCountOne" : "accounting.calendarEntryCountMany", [count]),
 }));
 const page=paginate(items,cursor,state,JSON.stringify([fromDay,untilDay,locale]),16);
 return {items:page.items,nextCursor:page.nextCursor};
});

operation('pending',async ()=>{
 const pending=[];
 for(const id of await pendingFileWrites()){
  const status=await fileWriteState(id);
  if(typeof status.path!=='string'||!status.path.startsWith('imports/'))pending.push(id);
 }
 return pending;
});
operation('outcome',async ({requestId})=>publicOutcome(await fileWriteOutcome(requestId)));
registerSettings();
registerView('main');
