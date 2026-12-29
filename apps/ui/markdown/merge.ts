export type MergeChoice = "local"|"remote"|"both";
export type MergeVersions = {base:string;local:string;remote:string};
export type MergePart = {text:string}|MergeVersions;
type Hunk={from:number;to:number;lines:string[];side:"local"|"remote"};
const lines=(source:string)=>source.match(/[^\n]*\n|[^\n]+$/g)??[];
const windowUnits=32768;
const matrixCells=65536;

function changedLines(base:string,branch:string) {
 const limit=Math.min(base.length,branch.length);
 let prefix=0,suffix=0;
 while(prefix+4096<=limit&&base.slice(prefix,prefix+4096)===branch.slice(prefix,prefix+4096))prefix+=4096;
 while(prefix<limit&&base[prefix]===branch[prefix])prefix++;
 const start=prefix?base.lastIndexOf("\n",prefix-1)+1:0;
 while(suffix+4096<=limit-start&&base.slice(-suffix-4096,suffix?-suffix:undefined)===branch.slice(-suffix-4096,suffix?-suffix:undefined))suffix+=4096;
 while(suffix<limit-start&&base[base.length-suffix-1]===branch[branch.length-suffix-1])suffix++;
 const tail=base.length-suffix;
 const atLine=(source:string,at:number)=>at===0||source[at-1]==="\n";
 const end=atLine(base,tail)&&atLine(branch,branch.length-suffix)?tail:base.indexOf("\n",tail)+1||base.length;
 const after=branch.length-(base.length-end);
 const repeated=(source:string,stop:number)=>stop>start&&start>=stop-start&&source.slice(start,stop)===source.slice(start-(stop-start),start);
 const ambiguous=start===end&&repeated(branch,after)||start===after&&repeated(base,end);
 return {start,end,after,ambiguous};
}

export function mergeBoundary({base,local,remote}:MergeVersions) {
 const common=base.slice(0,windowUnits);
 if(local.startsWith(common)&&remote.startsWith(common)){
  const cut=common.lastIndexOf("\n")+1;
  if(cut)return {base:cut,local:cut,remote:cut};
 }
 for(let at=common.length;at>4096;at-=4096){
  const cut=common.lastIndexOf("\n",at-1)+1;
  if(cut<512)break;
  const anchor=common.slice(cut-512,cut);
  if(base.indexOf(anchor)!==base.lastIndexOf(anchor))continue;
  const left=local.indexOf(anchor),right=remote.indexOf(anchor);
  if(left>=0&&right>=0&&left===local.lastIndexOf(anchor)&&right===remote.lastIndexOf(anchor))
   return {base:cut,local:left+anchor.length,remote:right+anchor.length};
 }
}

export function changedRegion({base,local,remote}:MergeVersions){
 const a=changedLines(base,local),b=changedLines(base,remote);
 const start=local===base?b.start:remote===base?a.start:Math.min(a.start,b.start);
 const end=local===base?b.end:remote===base?a.end:Math.max(a.end,b.end);
 const clip=(value:string)=>value.slice(start,value.length-(base.length-end));
 return {start,end,versions:{base:clip(base),local:clip(local),remote:clip(remote)}};
}
function hunks(base:string[], branch:string[], side:Hunk["side"]):Hunk[]|null {
 const width=branch.length+1, score=new Uint16Array((base.length+1)*width);
 for(let i=base.length-1;i>=0;i--)for(let j=branch.length-1;j>=0;j--)
   score[i*width+j]=base[i]===branch[j]?1+score[(i+1)*width+j+1]:Math.max(score[(i+1)*width+j],score[i*width+j+1]);
 const changes:Hunk[]=[];let i=0,j=0;
 while(i<base.length||j<branch.length){
   if(i<base.length&&j<branch.length&&base[i]===branch[j]){
    const here=score[i*width+j];
    if(here===score[(i+1)*width+j]||here===score[i*width+j+1])return null;
    i++;j++;continue;
   }
   const from=i,at=j;
   while(i<base.length||j<branch.length){
     if(i<base.length&&j<branch.length&&base[i]===branch[j])break;
     if(i<base.length&&j<branch.length&&score[i*width+j+1]===score[(i+1)*width+j]&&score[i*width+j+1]>score[(i+1)*width+j+1])return null;
     if(i===base.length||j<branch.length&&score[i*width+j+1]>score[(i+1)*width+j])j++;else i++;
   }
   changes.push({from,to:i,lines:branch.slice(at,j),side});
 }
 return changes;
}
function fineMerge(base:string,local:string,remote:string):MergePart[] {
 const original=lines(base),left=lines(local),right=lines(remote);
 if((original.length+1)*(left.length+right.length+2)>matrixCells)return [{base,local,remote}];
 const aChanges=hunks(original,left,"local"),bChanges=hunks(original,right,"remote");
 if(!aChanges||!bChanges)return [{base,local,remote}];
 const edits=[...aChanges,...bChanges].sort((a,b)=>a.from-b.from||a.to-b.to);
 const result:MergePart[]=[];
 function append(text:string){if(!text)return;const last=result.at(-1);if(last&&"text" in last)last.text+=text;else result.push({text});}
 let cursor=0;
 for(let i=0;i<edits.length;){
   const first=edits[i++],group=[first];let end=first.to;
   while(i<edits.length&&(edits[i].from<end||edits[i].from===first.from)){end=Math.max(end,edits[i].to);group.push(edits[i++]);}
   append(original.slice(cursor,first.from).join(""));
   const unchanged=original.slice(first.from,end).join("");
   const variant=(side:Hunk["side"])=>{
     let at=first.from,output="";
     for(const edit of group.filter(value=>value.side===side)){output+=original.slice(at,edit.from).join("")+edit.lines.join("");at=edit.to;}
     return output+original.slice(at,end).join("");
   };
   const a=variant("local"),b=variant("remote");
   if(a===b||b===unchanged)append(a);else if(a===unchanged)append(b);else result.push({base:unchanged,local:a,remote:b});
   cursor=end;
 }
 append(original.slice(cursor).join(""));return result;
}

export function planTextMerge(base:string,local:string,remote:string):MergePart[] {
 if(local===remote||remote===base)return [{text:local}];
 if(base===local)return [{text:remote}];
 const result:MergePart[]=[];
 let origin=0,left=0,right=0;
 const append=(text:string)=>{if(text)result.push({text});};
 for(;;){
  const versions={base:base.slice(origin,origin+windowUnits*2),local:local.slice(left,left+windowUnits*2),remote:remote.slice(right,right+windowUnits*2)};
  const last=origin+versions.base.length===base.length&&left+versions.local.length===local.length&&right+versions.remote.length===remote.length;
  if(!last){
   const cut=mergeBoundary(versions);
   if(!cut)return [{base,local,remote}];
   versions.base=versions.base.slice(0,cut.base);
   versions.local=versions.local.slice(0,cut.local);
   versions.remote=versions.remote.slice(0,cut.remote);
  }
  const section=versions.base,a=versions.local,b=versions.remote;
  if(a===b||section===b)append(a);
  else if(section===a)append(b);
  else {
   const localChange=changedLines(section,a),remoteChange=changedLines(section,b);
   const first=localChange.start<=remoteChange.start?localChange:remoteChange;
   const second=first===localChange?remoteChange:localChange;
   if(first.ambiguous||second.ambiguous)result.push(versions);
   else if(first.end<=second.start&&first.start!==second.start){
    append((first===localChange?a:b).slice(0,first.after));
    append(section.slice(first.end,second.start));
    append((second===localChange?a:b).slice(second.start));
   }else{
    const {start,end,versions:change}=changedRegion(versions);
    append(section.slice(0,start));
    for(const part of fineMerge(change.base,change.local,change.remote))result.push(part);
    append(section.slice(end));
   }
  }
  if(last)return result;
  origin+=section.length;left+=a.length;right+=b.length;
 }
}
export function resolveTextMerge(parts:readonly MergePart[],choices:readonly (MergeChoice|undefined)[]=[]):string|null {
 let index=0,result="";
 for(const part of parts){
   if("text" in part){result+=part.text;continue;}
   const choice=choices[index++];
   if(choice==="local"||choice==="remote"){result+=part[choice];continue;}
   if(choice!=="both")return null;
   if(part.local===part.remote){result+=part.local;continue;}
   const {start,end,after}=changedLines(part.local,part.remote);
   const left=part.local.slice(start,end),right=part.remote.slice(start,after);
   const newline=[part.base,part.local,part.remote].some(value=>value.includes("\r\n"))?"\r\n":"\n";
   result+=part.local.slice(0,start)+left+(left&&right&&!left.endsWith("\n")?newline:"")+right+part.local.slice(end);
 }
 return result;
}
