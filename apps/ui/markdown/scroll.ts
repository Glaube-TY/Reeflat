import type {BlockSpan} from "./structure";

export interface SourceRange {from:number;to:number;top:number;height:number}
const clamp=(value:number,min:number,max:number)=>Math.max(min,Math.min(max,value));
export function rangeAtLine<T extends SourceRange>(ranges:T[],line:number):T|undefined {
  let found:T|undefined,distance=Infinity;
  for(const range of ranges){
    const next=line<range.from?range.from-line:line>=range.to?line-range.to+1:0;
    if(next<distance||next===distance&&range.to-range.from<(found!.to-found!.from)) {found=range;distance=next;}
  }
  return found;
}
export function offsetForLine(ranges:SourceRange[],line:number):number|undefined {
  const range=rangeAtLine(ranges,line);
  return range&&range.top+range.height*clamp((line-range.from)/Math.max(1,range.to-range.from),0,1);
}
export function lineForOffset(ranges:SourceRange[],offset:number):number|undefined {
  let found:SourceRange|undefined,distance=Infinity;
  for(const range of ranges){
    const next=Math.max(range.top-offset,offset-range.top-range.height,0);
    if(next<distance||next===distance&&range.height<(found?.height??Infinity)){found=range;distance=next;}
  }
  return found&&found.from+(found.to-found.from)*clamp((offset-found.top)/Math.max(1,found.height),0,1);
}

export type ReadingAnchor={version:number;id:number;offset:number;inside:number;y:number};

export function mapReadingAnchor(anchor:ReadingAnchor,version:number,from:number,removed:number,inserted:number){
  const old=anchor.offset+anchor.inside;
  const shift=old<from?0:old>=from+removed?inserted-removed:from+inserted-old;
  const offset=anchor.offset<from?anchor.offset:Math.max(from,anchor.offset+shift);
  return {...anchor,version,offset,inside:Math.max(0,old+shift-offset)};
}

export class RowHeights {
  private readonly entries=new Map<number,{layout:string;value:string;kind:string;height:number}>();
  get(row:BlockSpan,layout:string){
    const entry=this.entries.get(row.id);
    return entry?.layout===layout&&entry.kind===row.kind&&entry.value===row.source?entry.height:undefined;
  }
  set(row:BlockSpan,layout:string,height:number){
    if(!Number.isFinite(height)||height<=0||this.get(row,layout)===height)return false;
    this.entries.delete(row.id);
    if(this.entries.size>=384)this.entries.delete(this.entries.keys().next().value!);
    this.entries.set(row.id,{layout,kind:row.kind,value:row.source,height});
    return true;
  }
}
