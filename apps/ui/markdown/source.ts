import {documentText} from "./session";

export interface Selection {anchor:number;head:number}
export interface RawEdit {from:number;removed:string;inserted:string}
export interface Change {source:string;selection:Selection;edits:RawEdit[]}
export function replaceSource(source:string, from:number, to:number, insert:string, anchor=from+insert.length, head=anchor):Change {
  if (!Number.isSafeInteger(from)||!Number.isSafeInteger(to)||from<0||to<from||to>source.length) throw new Error("invalid_selection");
  return {source:source.slice(0,from)+insert+source.slice(to),selection:{anchor,head},edits:[{from,removed:source.slice(from,to),inserted:insert}]};
}
export function treePosition(source:string, offset:number) {
  const bounded=Math.max(0,Math.min(offset,source.length));
  return bounded+1+source.slice(0,bounded).split("\n").length-1;
}
export function activeLines(source:string, selection:Selection) {
  const from=Math.min(selection.anchor,selection.head), to=Math.max(selection.anchor,selection.head);
  const view=documentText(source);
  const first=view.position(from).line,last=view.position(to).line;
  const result=[];
  for(let line=first;line<=last;line++){
    const left=view.lines[line],right=(view.lines[line+1]??view.value.length+1)-1;
    if(line!==first&&view.original(left)===to)break;
    result.push({from:view.original(left),to:view.original(right),text:view.value.slice(left,right),separator:view.nearby(line)});
  }
  return result;
}
