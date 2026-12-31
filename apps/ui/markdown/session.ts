import type {EditorChange,EditorPosition} from "nsh/base";
import {floorIndex} from "./structure";
import type {RawEdit} from "./source";

export function documentText(raw:string,origin=0){
  const start=Number(!origin&&raw.startsWith("\uFEFF"));
  const pairs:number[]=[];
  const value=raw.slice(start).replace(/\r\n?/g,(separator,offset)=>{
    if(separator.length===2)pairs.push(offset-pairs.length);
    return "\n";
  });
  const lines=[0];
  for(let next=value.indexOf("\n");next>=0;next=value.indexOf("\n",next+1))lines.push(next+1);
  const original=(offset:number)=>start+offset+1+floorIndex(pairs.length,i=>pairs[i]<offset);
  const display=(offset:number)=>Math.max(0,offset-start-1-floorIndex(pairs.length,i=>pairs[i]+i+start<offset));
  function position(offset:number){
    const at=display(offset),line=floorIndex(lines.length,i=>lines[i]<=at);
    return {line,column:at-lines[line]};
  }
  function separator(line:number){
    const at=line<0?undefined:lines[line+1];
    return at===undefined?"":raw.slice(original(at-1),original(at));
  }
  const nearby=(line:number)=>separator(line)||separator(line-1)||"\n";
  function boundary({line,column}:EditorPosition){
    const at=lines[line]+column;
    if(!Number.isSafeInteger(line)||!Number.isSafeInteger(column)||column<0||lines[line]===undefined||
      at>=(lines[line+1]??value.length+1)||/[\uDC00-\uDFFF]/.test(value.charAt(at)))return -1;
    return at;
  }
  function edited(change:EditorChange){
    const edits:RawEdit[]=[],parts:string[]=[];
    const restore=!!start||raw.includes("\r");
    let previous=0,consumed=0;
    for(let i=change.edits.length-1;i>=0;i--){
      const {range,text}=change.edits[i];
      const left=boundary(range.start),right=boundary(range.end);
      if(left<previous||right<left||!change.value.startsWith(value.slice(previous,left),consumed))return;
      consumed+=left-previous;
      const normalized=text.replace(/\r\n?/g,"\n");
      if(!change.value.startsWith(normalized,consumed))return;
      consumed+=normalized.length;
      const from=original(left),to=original(right);
      let line=range.start.line;
      const ending=nearby(line);
      const inserted=restore?normalized.replace(/\n/g,()=>line<range.end.line?separator(line++):ending):normalized;
      if(restore)parts.push(raw.slice(original(previous),from),inserted);
      edits.push({from,removed:raw.slice(from,to),inserted});
      previous=right;
    }
    if(change.value.length!==consumed+value.length-previous||!change.value.startsWith(value.slice(previous),consumed))return;
    if(!restore)return {source:change.value,edits};
    parts.push(raw.slice(original(previous)));
    let previousCR=false;
    for(const part of parts)if(part){
      if(previousCR&&part.startsWith("\n"))return;
      previousCR=part.endsWith("\r");
    }
    return {source:raw.slice(0,start)+parts.join(""),edits};
  }
  return {value,lines,start,original,position,edited,nearby,
    offset:({line,column}:EditorPosition)=>original(Math.min(value.length,(lines[line]??value.length)+column))};
}
export type DocumentText=ReturnType<typeof documentText>;
