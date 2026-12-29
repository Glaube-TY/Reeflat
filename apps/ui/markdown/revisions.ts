import {signal} from "nsh";
import {replaceSource} from "./source";

export function codePoints(text:string) {
  return text.replace(/[\uD800-\uDBFF](?=[\uDC00-\uDFFF])/g,"").length;
}

function common(limit:number,matches:(length:number)=>boolean) {
  if(matches(limit))return limit;
  let start=0;
  while(start+1<limit){
    const middle=(start+limit)>>>1;
    if(matches(middle))start=middle;else limit=middle;
  }
  return start;
}

export function difference(before:string,after:string,at:number) {
  const prefix=Math.min(at,before.length,after.length);
  let from=common(prefix,length=>before.slice(0,length)===after.slice(0,length));
  let tail=common(Math.min(before.length,after.length)-from,length=>before.slice(before.length-length)===after.slice(after.length-length));
  if(from&&/[\uD800-\uDBFF]/.test(before[from-1]))from--;
  if(tail&&/[\uDC00-\uDFFF]/.test(before[before.length-tail]))tail--;
  return {from,removed:before.slice(from,before.length-tail),inserted:after.slice(from,after.length-tail)};
}

export function documentHistory() {
  type Edit=ReturnType<typeof difference>;
  const edits:Edit[]=[],cursor=signal(0),length=signal(0);
  let units=0;
  function remove(edit:Edit){units-=edit.removed.length+edit.inserted.length;}
  function reset(){edits.length=0;units=0;cursor.set(0);length.set(0);}
  function record(edit:Edit,origin=0){
    edits.splice(cursor()).forEach(remove);
    edits.push({...edit,from:edit.from+origin});units+=edit.removed.length+edit.inserted.length;
    while(edits.length>1&&(edits.length>200||units>8388608))remove(edits.shift()!);
    cursor.set(edits.length);length.set(edits.length);
  }
  function move(source:string,forward:boolean,origin=0){
    const edit=edits[cursor()-(forward?0:1)];
    if(!edit)return;
    const from=edit.from-origin;
    const expected=forward?edit.removed:edit.inserted;
    if(from<0||from>source.length||!source.startsWith(expected,from))return;
    const change=replaceSource(source,from,from+expected.length,forward?edit.inserted:edit.removed);
    cursor.set(cursor()+(forward?1:-1));
    return change;
  }
  return {record,reset,move,canUndo:()=>cursor()>0,canRedo:()=>cursor()<length()};
}
