export type MergeChoice = "local"|"remote"|"both";
export type MergePart = {text:string}|{base:string;local:string;remote:string};
type Hunk={from:number;to:number;lines:string[];side:"local"|"remote"};
const lines=(source:string)=>source.match(/[^\n]*\n|[^\n]+$/g)??[];
function hunks(base:string[], branch:string[], side:Hunk["side"]):Hunk[] {
 const width=branch.length+1, score=new Uint16Array((base.length+1)*width);
 for(let i=base.length-1;i>=0;i--)for(let j=branch.length-1;j>=0;j--)
   score[i*width+j]=base[i]===branch[j]?1+score[(i+1)*width+j+1]:Math.max(score[(i+1)*width+j],score[i*width+j+1]);
 const changes:Hunk[]=[];let i=0,j=0;
 while(i<base.length||j<branch.length){
   if(i<base.length&&j<branch.length&&base[i]===branch[j]){i++;j++;continue;}
   const from=i,at=j;
   while(i<base.length||j<branch.length){
     if(i<base.length&&j<branch.length&&base[i]===branch[j])break;
     if(i===base.length||j<branch.length&&score[i*width+j+1]>score[(i+1)*width+j])j++;else i++;
   }
   changes.push({from,to:i,lines:branch.slice(at,j),side});
 }
 return changes;
}
export function planTextMerge(base:string,local:string,remote:string):MergePart[] {
 if(local===remote||remote===base)return [{text:local}];
 if(base===local)return [{text:remote}];
 const original=lines(base),left=lines(local),right=lines(remote);
 if(Math.max(original.length,left.length,right.length)>4096||original.length*(left.length+right.length)>2000000)return [{base,local,remote}];
 const edits=[...hunks(original,left,"local"),...hunks(original,right,"remote")].sort((a,b)=>a.from-b.from||a.to-b.to);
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
export function resolveTextMerge(parts:readonly MergePart[],choices:readonly (MergeChoice|undefined)[]=[]):string|null {
 let index=0,result="";
 for(const part of parts){
   if("text" in part){result+=part.text;continue;}
   const choice=choices[index++];
   if(choice==="local"||choice==="remote"){result+=part[choice];continue;}
   if(choice!=="both")return null;
   const a=lines(part.local),b=lines(part.remote);let start=0,end=0;
   while(start<a.length&&start<b.length&&a[start]===b[start])start++;
   while(end<a.length-start&&end<b.length-start&&a[a.length-end-1]===b[b.length-end-1])end++;
   const left=a.slice(start,a.length-end).join(""),right=b.slice(start,b.length-end).join("");
   const newline=(part.base+part.local+part.remote).includes("\r\n")?"\r\n":"\n";
   result+=a.slice(0,start).join("")+left+(left&&right&&!left.endsWith("\n")?newline:"")+right+(end?a.slice(-end).join(""):"");
 }
 return result;
}
