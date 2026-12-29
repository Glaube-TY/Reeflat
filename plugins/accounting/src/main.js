import {translate} from '../i18n/messages.mts';
import {deleteFile,fileWriteOutcome,fileWriteState,listFiles,pendingFileWrites,readConfiguration,
 registerOperation,registerSettings,registerView,rejectOperation,writeTextFile} from '@reeflat/plugin';
import {boundedMoney,boundedText,categoriesFor,idKey,monthRange,postings,validDay} from './model';
import {accountValues,budgetValues,entryValues,scheduleValues} from './rules';
import {projectionSchema} from './imported-records';

const invalid=()=>rejectOperation('invalid_argument');
const conflict=()=>rejectOperation('conflict');
const json='application/json';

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

async function readProjection(query){
 for(let step=0;step<24;step++){
  const page=await listFiles({projection:{schema:projectionSchema,...query}});
  if(page.rejected){
   if(query.progress)return {pending:false,state:"",processed:0,batch:page};
   invalid();
  }
  if(!page.pending||query.progress)return page;
 }
 rejectOperation('plugin_index_not_ready');
}

operation('prepare',async()=>readProjection({progress:true}));

function snapshot(){
 const view={state:null,async read(group,query={}){
  const page=await readProjection({group,...query});
  if(view.state&&view.state!==page.state)conflict();
  view.state=page.state;
  return page;
 }};
 view.one=async(group,id)=>idKey(id)?(await view.read(group,{id})).items[0]:invalid();
 return view;
}

function selection({month,fromDay,untilDay,accountId,category,kind,cursor,around}){
 const span=month===undefined?null:monthRange(month);
 if(month!==undefined&&!span||accountId!==undefined&&!idKey(accountId)||
    kind!==undefined&&!['expense','income','transfer','adjustment','refund'].includes(kind)||
    category!==undefined&&!boundedText(category,64)||fromDay!==undefined&&!validDay(fromDay)||
    untilDay!==undefined&&!validDay(untilDay)||fromDay&&untilDay&&fromDay>untilDay)invalid();
 return {from:span&&(!fromDay||span[0]>fromDay)?span[0]:fromDay,until:span?.[1],through:untilDay,
  filters:{account:accountId,category,kind},cursor,around};
}

async function posted(view,id,through){
 const page=await view.read('entries',{filters:{account:id},through,aggregate:{by:['kind','accountId'],sum:'amountMinor',equals:{accountId:id}}});
 if(page.nextCursor)invalid();
 let total=0n;
 for(const {keys:[kind,source],sum} of page.items)total+=BigInt(sum)*(kind==='expense'||kind==='transfer'&&source?-1n:1n);
 return total;
}

async function account(view,id){
 const row=await view.one('accounts',id);
 if(!row)invalid();
 return row;
}

async function referenced(view,...entries){
 const accounts=new Map();
 for(const row of entries)if(row)for(const key of [row.accountId,row.targetId])
  if(key&&!accounts.has(key))accounts.set(key,await account(view,key));
 return accounts;
}

operation('accounts',async input=>{
 const view=snapshot(),page=await view.read('accounts',{...input,limit:16});
 for(const row of page.items){
  accountValues(row);
  const balance=await posted(view,row.accountId);
  row.postedMinor=Number(balance);
  if(!boundedMoney(row.postedMinor)||!boundedMoney(row.openingMinor+row.postedMinor)||row.archived&&row.openingMinor+row.postedMinor!==0)invalid();
 }
 return page;
});

operation('assets',async ()=>snapshot().read('accounts',{filters:{archived:false},aggregate:{by:['currency'],
 balance:{key:'accountId',initial:'openingMinor',group:'entries',field:'account',value:'amountMinor',direction:'kind',subtract:['expense','transfer']}}}));

operation('entries',async input=>snapshot().read('entries',{...selection(input),limit:12}));
operation('totals',async input=>{
 const by=['currency','kind'];
 if(input.bucket==='day')by.push('day');
 if(input.bucket==='category')return snapshot().read('entries',{...selection(input),limit:16,
  aggregate:{by:['currency','category'],sum:'amountMinor',split:'parts',negate:{kind:'refund'},whereIn:{kind:['expense','refund']}}});
 if(input.bucket&&!['day','category'].includes(input.bucket))invalid();
 return snapshot().read('entries',{...selection(input),aggregate:{by,sum:'amountMinor'}});
});

async function current(view,group,id,{expectedRevision,expectedVersionId}){
 if(!idKey(id)||!Number.isSafeInteger(expectedRevision)||expectedRevision<0||
    (expectedRevision===0?expectedVersionId!==undefined:!idKey(expectedVersionId)))invalid();
 const existing=await view.one(group,id);
 if(expectedRevision===0?existing:existing?.revision!==expectedRevision||existing.versionId!==expectedVersionId)conflict();
 return existing;
}

function publicOutcome(result){
 return {outcome:result.status==='committed'?'confirmed':result.status==='superseded'?'rejected':'unknown',
  ...(result.fileId?{entityId:result.fileId}:{})};
}

async function save(group,view,id,{requestId,expectedRevision},values,previous){
 if(!idKey(requestId))invalid();
 const original=await fileWriteOutcome(requestId);
 if(original.status!=='unknown'||original.fileId)rejectOperation('plugin_outcome_unknown');
 const importId=previous?.importId;
 const request={fileId:id,requestId,expectedRevision:expectedRevision-(importId?1:0),expectedState:view.state};
 const result=values===null&&!importId?await deleteFile(request):await writeTextFile({
  ...request,fileExtension:'json',mime:json,...(request.expectedRevision===0?{path:group+'/'+id+'.json'}:{}),
  text:JSON.stringify({...values,...(values===null?{removed:true}:{}),...(importId?{importId}:{})}),
 });
 if(result.status!=='committed'||result.fileId!==id||result.requestId!==requestId)rejectOperation('plugin_outcome_unknown');
 return publicOutcome(result);
}

operation('save-account',async input=>{
 const view=snapshot(),id=input.accountId,previous=await current(view,'accounts',id,input);
 const values=accountValues({...input,statement:previous?.statement});
 if(previous&&(previous.currency!==values.currency||previous.openingMinor!==values.openingMinor)||!previous&&values.archived)invalid();
 if(values.archived&&(BigInt(values.openingMinor)+await posted(view,id)!==0n||
    (await view.read('schedules',{filters:{account:id,active:true}})).totalCount))invalid();
 return save('accounts',view,id,input,values,previous);
});

operation('statement-balance',async ({accountId,day})=>{
 if(!validDay(day))invalid();
 const view=snapshot(),row=await account(view,accountId);
 return {balanceMinor:(BigInt(row.openingMinor)+await posted(view,accountId,day)).toString(),currency:row.currency};
});
operation('reconcile',async input=>{
 const view=snapshot(),previous=await current(view,'accounts',input.accountId,input);
 if(!previous||input.undo&&(!previous.statement||input.day!==undefined||input.amountMinor!==undefined))invalid();
 const {accountId,day,amountMinor}=input;
 if(!input.undo&&(!validDay(day)||!boundedMoney(amountMinor)||previous.statement&&day<previous.statement.day))invalid();
 if(!input.undo&&BigInt(previous.openingMinor)+await posted(view,accountId,day)!==BigInt(amountMinor))
  return {outcome:'rejected',reason:'statement_mismatch'};
 const values=accountValues({...previous,statement:input.undo?undefined:{day,amountMinor}});
 return save('accounts',view,accountId,input,values,previous);
});

async function refundBalance(view,expense,except){
 const page=await view.read('entries',{filters:{refund:expense.entryId},aggregate:{by:['category','accountId','currency'],sum:'amountMinor',split:'parts',except}});
 if(page.nextCursor||page.items.length&&expense.kind!=='expense')invalid();
 const left=new Map(categoriesFor(expense).map(part=>[part.category,part.amountMinor]));
 for(const {keys:[category,id,currency],min,sum} of page.items){
  const value=left.get(category)-Number(sum);
  if(!(value>=0)||min<expense.day||id!==expense.accountId||currency!==expense.currency)invalid();
  left.set(category,value);
 }
 return left;
}

async function writeEntry(view,input,remove=false,occurrence){
 const previous=await current(view,'entries',input.entryId,input);
 if(remove&&!previous)invalid();
 const accounts=await referenced(view,previous,remove?null:input);
 const next=remove?null:entryValues({...input,targetId:input.targetId??null,category:input.category??null,
  memo:input.memo??null,occurrence:occurrence??previous?.occurrence},accounts);
 if(previous?.refundOf&&next&&next.refundOf!==previous.refundOf)invalid();
 const changes=new Map();
 for(const entry of [previous,next])if(entry)for(const [id,amount] of postings(entry)){
  const source=accounts.get(id);
  if(source.statement&&entry.day<=source.statement.day)return {outcome:'rejected',reason:'statement_locked'};
  if(next===entry&&source.archived)invalid();
  changes.set(id,(changes.get(id)??0n)+BigInt(next===entry?amount:-amount));
 }
 for(const [id,delta] of changes){
  const source=accounts.get(id),amount=Number(await posted(view,id)+delta),balance=amount+source.openingMinor;
  if(!boundedMoney(amount)||!boundedMoney(balance)||source.archived&&balance)invalid();
 }
 if(previous?.kind==='expense')await refundBalance(view,{...next,entryId:input.entryId});
 if(next?.refundOf){
  const source=await view.one('entries',next.refundOf);
  if(source?.kind!=='expense'||source.entryId===input.entryId||source.accountId!==next.accountId||next.day<source.day)invalid();
  const left=await refundBalance(view,source,input.entryId);
  for(const part of categoriesFor(next))if((left.get(part.category)??0)<part.amountMinor)invalid();
 }
 return save('entries',view,input.entryId,input,next,previous);
}
operation('save-entry',async input=>writeEntry(snapshot(),input));
operation('remove-entry',async input=>writeEntry(snapshot(),input,true));
operation('refund-balance',async ({entryId,except})=>{
 const view=snapshot(),entry=await view.one('entries',entryId);
 if(entry?.kind!=='expense'||except&&!idKey(except))invalid();
 return [...await refundBalance(view,entry,except)].map(([category,amountMinor])=>({category,amountMinor}));
});

operation('budgets',async ({month,cursor,around})=>{
 if(month!==undefined&&!monthRange(month))invalid();
 const view=snapshot(),page=await view.read('budgets',{filters:{month},cursor,around,limit:16});
 for(const row of page.items){
  const [from,until]=monthRange(row.month);
  const result=await view.read('entries',{from,until,filters:{category:row.category??undefined},
   aggregate:{by:[],sum:'amountMinor',split:'parts',negate:{kind:'refund'},whereIn:{kind:['expense','refund']},
    wherePart:{currency:row.currency,category:row.category??undefined}}});
  row.spent=result.items[0]?.sum??'0';
 }
 return page;
});
operation('save-budget',async input=>{
 const view=snapshot(),previous=await current(view,'budgets',input.budgetId,input);
 if(input.remove&&!previous)invalid();
 const values=input.remove?null:budgetValues({...input,category:input.category??null});
 if(values){
  const filters={month:values.month,currency:values.currency};
  const page=await view.read('budgets',{filters,aggregate:{by:['category'],only:{category:values.category},except:input.budgetId}});
  if(page.totalCount)invalid();
 }
 return save('budgets',view,input.budgetId,input,values,previous);
});

async function sequence(view,row){
 const {scheduleId,frequency,day}=row;
 if(!validDay(day)||!['weekly','monthly','yearly'].includes(frequency))invalid();
 const interval=frequency==='weekly'?{days:7}:{months:frequency==='monthly'?1:12};
 const {firstMissing,occupied}=await view.read('entries',{sequence:{field:'occurrence.scheduleId',target:scheduleId,start:day,...interval}});
 return {nextDay:row.active?firstMissing:null,hasHistory:occupied};
}
operation('schedules',async input=>{
 const view=snapshot(),page=await view.read('schedules',{...input,limit:12});
 for(const row of page.items)Object.assign(row,await sequence(view,row));
 return page;
});
operation('save-schedule',async input=>{
 const view=snapshot(),previous=await current(view,'schedules',input.scheduleId,input);
 const recorded=previous&&(await view.read('entries',{filters:{schedule:input.scheduleId},limit:1})).totalCount;
 if(input.remove){
  if(!previous||recorded)invalid();
  return save('schedules',view,input.scheduleId,input,null,previous);
 }
 const accounts=await referenced(view,input);
 const values=scheduleValues({...input,targetId:input.targetId??null,category:input.category??null},accounts);
 if(values.active&&[...accounts.values()].some(item=>item.archived))invalid();
 if(recorded&&(previous.day!==values.day||previous.frequency!==values.frequency))invalid();
 return save('schedules',view,input.scheduleId,input,values,previous);
});
operation('post-schedule',async input=>{
 const view=snapshot(),schedule=await current(view,'schedules',input.scheduleId,input);
 const next=schedule&&(await sequence(view,schedule)).nextDay;
 if(!next||next!==input.day||!idKey(input.entryId))conflict();
 return writeEntry(view,{...schedule,entryId:input.entryId,requestId:input.requestId,expectedRevision:0,
  day:input.postingDay??next,memo:schedule.name},false,{scheduleId:input.scheduleId,day:next});
});

operation('calendar-items',async ({fromDay,untilDay,locale,cursor})=>{
 if(!validDay(fromDay)||!validDay(untilDay)||fromDay>=untilDay||Date.parse(untilDay)-Date.parse(fromDay)>372*86400000)invalid();
 if(!(await readConfiguration()).values.calendar_summary)return {items:[],nextCursor:null};
 const page=await snapshot().read('entries',{from:fromDay,until:untilDay,aggregate:{by:['day']},limit:16,cursor});
 const items=page.items.map(({keys:[day],count})=>({
  id:day,start:day,title:translate(locale,count===1?"accounting.calendarEntryCountOne":"accounting.calendarEntryCountMany",[count]),
 }));
 return {items,nextCursor:page.nextCursor};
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
