export interface Selection {anchor:number;head:number}
export interface Change {source:string;selection:Selection}
export interface SourceLine {from:number;to:number;text:string}
export function sourceLines(source:string):SourceLine[] {
  let position=0;
  return source.split("\n").map(text=>{const from=position;position+=text.length+1;return {from,to:position-1,text};});
}
export function replaceSource(source:string, from:number, to:number, insert:string, anchor=from+insert.length, head=anchor):Change {
  if (!Number.isSafeInteger(from)||!Number.isSafeInteger(to)||from<0||to<from||to>source.length) throw new Error("invalid_selection");
  return {source:source.slice(0,from)+insert+source.slice(to),selection:{anchor,head}};
}
export function treePosition(source:string, offset:number) {
  const bounded=Math.max(0,Math.min(offset,source.length));
  return bounded+1+source.slice(0,bounded).split("\n").length-1;
}
export function activeLines(source:string, selection:Selection) {
  const from=Math.min(selection.anchor,selection.head), to=Math.max(selection.anchor,selection.head);
  return sourceLines(source).filter(line=>line.to>=from&&(line.from<to||from===to&&line.from<=to));
}
