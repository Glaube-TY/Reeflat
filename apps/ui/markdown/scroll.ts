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
