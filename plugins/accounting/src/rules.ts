import {accountKinds,boundedMoney,boundedText,currencyOf,idKey,monthRange,validDay,
 type Account,type Budget,type Entry,type Part,type Schedule} from './model';

export type AccountValues = Omit<Account,'accountId'|'revision'|'versionId'|'postedMinor'>;
export type EntryValues = Omit<Entry,'entryId'|'revision'|'versionId'>;
export type BudgetValues = Omit<Budget,'budgetId'|'revision'|'versionId'>;
export type ScheduleValues = Omit<Schedule,'scheduleId'|'revision'|'versionId'>;

function check(condition:unknown):asserts condition {
 if(!condition)throw Error('invalid_argument');
}

export function accountValues(value:Record<string,unknown>):AccountValues {
 const {name,kind,currency,openingMinor,archived,statement}=value;
 check(boundedText(name,80)&&accountKinds.includes(kind as Account['kind'])&&
  typeof currency==='string'&&currencyOf(currency)===currency&&boundedMoney(openingMinor)&&typeof archived==='boolean');
 const confirmed=statement as Account['statement'];
 check(confirmed===undefined||confirmed&&validDay(confirmed.day)&&boundedMoney(confirmed.amountMinor));
 return {name:name.trim(),kind:kind as Account['kind'],currency,openingMinor,archived,...(confirmed?{statement:confirmed}:{})};
}

function allocations(value:unknown,amountMinor:number) {
 if(value===undefined)return undefined;
 check(Array.isArray(value)&&value.length>=2&&value.length<=16);
 const parts:Part[]=[],categories=new Set<string>();
 let sum=0;
 for(const part of value){
  check(part&&boundedText(part.category,64)&&boundedMoney(part.amountMinor)&&part.amountMinor>0);
  const category=part.category.trim();
  check(!categories.has(category));
  categories.add(category);
  sum+=part.amountMinor;
  parts.push({category,amountMinor:part.amountMinor});
 }
 check(sum===amountMinor);
 return parts;
}

export function entryValues(value:Record<string,unknown>,accounts:ReadonlyMap<string,AccountValues>):EntryValues {
 const {day,kind,amountMinor,accountId,targetId,category,memo,tags,refundOf,occurrence}=value;
 check(validDay(day)&&(kind==='expense'||kind==='income'||kind==='transfer'||kind==='adjustment'||kind==='refund')&&
  boundedMoney(amountMinor)&&amountMinor!==0&&(kind==='adjustment'||amountMinor>0)&&idKey(accountId));
 check(memo===null||boundedText(memo,240));
 check(tags===undefined||boundedText(tags,160));
 const source=accounts.get(accountId);
 check(source);
 if(kind==='transfer'){
  check(idKey(targetId)&&targetId!==accountId&&accounts.get(targetId)?.currency===source.currency);
 }else check(targetId===null);
 const parts=allocations(value.parts,amountMinor);
 const categorized=kind==='expense'||kind==='income'||kind==='refund';
 check(categorized ? parts?category===null:boundedText(category,64) : category===null&&!parts);
 check(kind==='refund'?idKey(refundOf):refundOf===undefined);
 const bill=occurrence as Entry['occurrence'];
 check(bill===undefined||bill&&kind!=='refund'&&kind!=='adjustment'&&idKey(bill.scheduleId)&&validDay(bill.day));
 return {day,kind,amountMinor,currency:source.currency,accountId,targetId:targetId as string|null,
  category:typeof category==='string'?category.trim():null,memo:memo?.trim()??null,...(tags?{tags:tags.trim()}:{}),
  ...(parts?{parts}:{}),...(typeof refundOf==='string'?{refundOf}:{}),...(bill?{occurrence:bill}:{})};
}

export function budgetValues(value:Record<string,unknown>):BudgetValues {
 const {month,currency,category,amountMinor}=value;
 check(typeof month==='string'&&monthRange(month)&&typeof currency==='string'&&
  currencyOf(currency)===currency&&(category===null||boundedText(category,64))&&boundedMoney(amountMinor)&&amountMinor>0);
 return {month,currency,category:category?.trim()??null,amountMinor};
}

export function scheduleValues(value:Record<string,unknown>,accounts:ReadonlyMap<string,AccountValues>):ScheduleValues {
 const {name,frequency,active}=value;
 check(boundedText(name,80)&&(frequency==='weekly'||frequency==='monthly'||frequency==='yearly')&&typeof active==='boolean');
 const {day,kind,amountMinor,accountId,targetId,category,currency}=entryValues({...value,memo:null},accounts);
 check(kind==='expense'||kind==='income'||kind==='transfer');
 return {name:name.trim(),frequency,active,day,kind,amountMinor,accountId,targetId,category,currency};
}
