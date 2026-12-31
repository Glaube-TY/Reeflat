import {signal} from "nsh";
import type {Change,RawEdit} from "./source";

export function codePoints(text:string) {
  return text.replace(/[\uD800-\uDBFF](?=[\uDC00-\uDFFF])/g,"").length;
}

export function snapshotSpan(before:string,after:string):RawEdit{
  const limit=Math.min(before.length,after.length);
  let from=0,tail=0;
  while(from+4096<=limit&&before.slice(from,from+4096)===after.slice(from,from+4096))from+=4096;
  while(from<limit&&before[from]===after[from])from++;
  if(from&&/[\uD800-\uDBFF]/.test(before[from-1]))from--;
  while(tail+4096<=limit-from&&before.slice(-tail-4096,-tail||undefined)===after.slice(-tail-4096,-tail||undefined))tail+=4096;
  while(tail<limit-from&&before[before.length-1-tail]===after[after.length-1-tail])tail++;
  if(tail&&/[\uDC00-\uDFFF]/.test(before[before.length-tail]))tail--;
  return {from,removed:before.slice(from,before.length-tail),inserted:after.slice(from,after.length-tail)};
}

export function documentHistory() {
  const transactions:RawEdit[][]=[],cursor=signal(0),length=signal(0);
  let units=0;
  function remove(batch:RawEdit[]){for(const edit of batch)units-=edit.removed.length+edit.inserted.length;}
  function reset(){transactions.length=0;units=0;cursor.set(0);length.set(0);}
  function record(batch:RawEdit[],origin=0){
    if(!batch.length)return;
    transactions.splice(cursor()).forEach(remove);
    for(const edit of batch)units+=edit.removed.length+edit.inserted.length;
    transactions.push(batch.map(edit=>({...edit,from:edit.from+origin})));
    while(transactions.length>1&&(transactions.length>200||units>8388608))remove(transactions.shift()!);
    cursor.set(transactions.length);length.set(transactions.length);
  }
  function move(source:string,forward:boolean,origin=0):Change|undefined{
    const batch=transactions[cursor()-(forward?0:1)];
    if(!batch)return;
    const parts:string[]=[],edits:RawEdit[]=[];
    let previous=0,shift=0;
    for(const edit of batch){
      const from=edit.from-origin-(forward?0:shift);
      const removed=forward?edit.removed:edit.inserted,inserted=forward?edit.inserted:edit.removed;
      if(from<previous||from>source.length||!source.startsWith(removed,from))return;
      parts.push(source.slice(previous,from),inserted);
      edits.push({from,removed,inserted});
      previous=from+removed.length;
      shift+=inserted.length-removed.length;
    }
    parts.push(source.slice(previous));
    const head=previous+shift;
    cursor.set(cursor()+(forward?1:-1));
    return {source:parts.join(""),edits,selection:{anchor:head,head}};
  }
  return {record,reset,move,canUndo:()=>cursor()>0,canRedo:()=>cursor()<length()};
}
