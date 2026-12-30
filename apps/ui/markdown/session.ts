import type {EditorPosition} from "nsh/base";
import {floorIndex} from "./structure";
import {difference} from "./revisions";

export function documentText(raw:string){
  const start=Number(raw.startsWith("\uFEFF"));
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
  function edited(next:string,caret:number){
    if(next===value)return raw;
    if(!raw.includes("\r"))return raw.slice(0,start)+next;
    const edit=difference(value,next,display(caret));
    const from=original(edit.from),to=original(edit.from+edit.removed.length);
    const line=position(from).line;
    const nearby=separator(line)||separator(line-1)||"\n";
    let index=line;
    const inserted=edit.inserted.replace(/\n/g,()=>lines[index+1]<=edit.from+edit.removed.length?separator(index++):nearby);
    return raw.slice(0,from)+inserted+raw.slice(to);
  }
  return {value,lines,start,original,position,edited,
    offset:({line,column}:EditorPosition)=>original(Math.min(value.length,(lines[line]??value.length)+column))};
}
export type DocumentText=ReturnType<typeof documentText>;
