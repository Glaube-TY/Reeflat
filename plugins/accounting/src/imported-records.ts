import {readTextFileChunk,rejectOperation} from '@reeflat/plugin';
import {idKey,boundedText} from './model';

export const recordKinds={accounts:'accountId',entries:'entryId',budgets:'budgetId',schedules:'scheduleId'} as const;
type RecordKind=keyof typeof recordKinds;
export const groups=Object.keys(recordKinds) as RecordKind[];
type ImportedRow=Record<string,unknown>&{origin?:string};
type ImportedRecords=Record<RecordKind,ImportedRow[]>&{format:1};
const columns:Record<RecordKind,readonly string[]>={
 accounts:['accountId','name','kind','currency','openingMinor','archived','statement','origin'],
 entries:['entryId','accountId','day','kind','amountMinor','currency','targetId','category','memo','origin','parts','refundOf','occurrence','tags'],
 budgets:['budgetId','month','currency','amountMinor','category','origin'],
 schedules:['scheduleId','name','day','frequency','active','kind','amountMinor','accountId','currency','targetId','category','origin'],
};
const recordLimit=20_000;
const importedFileLimit=1024*1024;

function decodeImportedRecords(text:string) {
 let packed;
 try{packed=JSON.parse(text);}catch{throw Error('invalid_argument');}
 if(packed?.format!==1)throw Error('invalid_argument');
 const records:ImportedRecords={format:1,accounts:[],entries:[],budgets:[],schedules:[]};
 const recordIds=new Set<string>(),origins=new Set<string>();
 let count=0;
 for(const group of groups){
  const fields=columns[group],packedRows=packed[group];
  if(!Array.isArray(packedRows))throw Error('invalid_argument');
  count+=packedRows.length;
  if(count>recordLimit)throw Error('invalid_argument');
  for(const values of packedRows){
   if(!Array.isArray(values)||values.length>fields.length)throw Error('invalid_argument');
   const row:ImportedRow=group==='entries'?{targetId:null,category:null,memo:null}:
    group==='schedules'?{targetId:null,category:null}:group==='budgets'?{category:null}:{};
   for(let index=0;index<values.length;index++)if(values[index]!==null)row[fields[index]]=values[index];
   const id=row[recordKinds[group]],origin=row.origin;
   if(!idKey(id)||recordIds.has(id)||origin!==undefined&&(!boundedText(origin,160)||origins.has(group+':'+origin)))throw Error('invalid_argument');
   recordIds.add(id);
   if(origin)origins.add(group+':'+origin);
   records[group].push(row);
  }
 }
 return records;
}

export async function readImportedRecords({fileId,versionId,revision,size}:{fileId:string;versionId:string;revision:number;size:number}){
 if(!Number.isSafeInteger(size)||size<6||size>importedFileLimit)rejectOperation('invalid_argument');
 const chunks:string[]=[];
 let offset=0;
 while(offset<size){
  const chunk=await readTextFileChunk(fileId,{offset,revision,maxTextBytes:8192});
  if(chunk.versionId!==versionId||chunk.offset!==offset)rejectOperation('conflict');
  const end=chunk.nextOffset??size;
  if(typeof chunk.text!=='string'||!chunk.text||end<=offset||end>size)rejectOperation('invalid_argument');
  chunks.push(chunk.text);
  offset=end;
 }
 return decodeImportedRecords(chunks.join(''));
}
