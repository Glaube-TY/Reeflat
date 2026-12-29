export interface Heading {from:number;end:number;to:number;level:number;text:string}
function caption(raw:string){
 return raw.trim().slice(0,512).replace(/!?\[([^\]]+)\]\([^)]*\)/g,"$1").replace(/(\*\*|__|~~|\x60)(.+?)\1/g,"$2").slice(0,256).replace(/[\uD800-\uDBFF]$/,"");
}

export class HeadingReader {
 readonly headings:Heading[]=[];
 readonly definitions=new Map<string,string>();
 private parents:Heading[]=[];
 private start=0;
 private units=0;
 private line="";
 private carriage=false;
 private fence="";
 private paragraph?:{from:number;text:string};

 private heading(from:number,end:number,level:number,text:string){
  while(this.parents.length&&this.parents[this.parents.length-1].level>=level)this.parents.pop()!.to=from;
  const entry={from,end,to:end,level,text:caption(text)};
  this.headings.push(entry);
  this.parents.push(entry);
 }

 private finishLine(end:number){
  const text=this.line,from=this.start;
  this.line="";this.start=end;
  const fence=/^ {0,3}(\x60{3,}|~{3,})(.*)$/.exec(text);
  if(this.fence){
   if(fence?.[1].startsWith(this.fence)&&!fence[2].trim())this.fence="";
   return;
  }
  const prior=this.paragraph;
  this.paragraph=undefined;
  if(fence&&(fence[1][0]==="~"||!fence[2].includes("\x60"))){this.fence=fence[1];return;}
  const atx=/^ {0,3}(#{1,6})(?:[ \t]+|$)(.*)$/.exec(text);
  if(atx){this.heading(from,end,atx[1].length,atx[2].replace(/(?:^|[ \t]+)#+[ \t]*$/,""));return;}
  if(prior&&/^ {0,3}(?:=+|-+)[ \t]*$/.test(text)){
   this.heading(prior.from,end,text.trim()[0]==="="?1:2,prior.text);
   return;
  }
  const definition=/^ {0,3}\[([^\]]+)\]:\s*\S/.exec(text);
  if(definition){
   const key=definition[1].trim().replace(/\s+/g," ").toLowerCase();
   if(!this.definitions.has(key)&&text.length<4096)this.definitions.set(key,text);
  }else if(text.trim()&&!/^(?: {4}|\t| {0,3}(?:>|[-+*]\s|\d+[.)]\s))/.test(text)){
   this.paragraph=prior?{from:prior.from,text:(prior.text+" "+text).slice(0,512)}:{from,text:text.slice(0,512)};
  }
 }

 push(text:string,final=false){
  let first=0;
  if(this.carriage){
   if(text[0]==="\n")first=1;
   this.finishLine(this.units+first);this.carriage=false;
  }
  const breaks=/\r\n|\r|\n/g;
  breaks.lastIndex=first;
  for(let match; (match=breaks.exec(text));){
   this.line+=text.slice(first,Math.min(match.index,first+4096-this.line.length));
   first=breaks.lastIndex;
   if(first===text.length&&match[0]==="\r"&&!final)this.carriage=true;
   else this.finishLine(this.units+first);
  }
  this.line+=text.slice(first,first+4096-this.line.length);
  this.units+=text.length;
  if(final){
   if(this.start<this.units)this.finishLine(this.units);
   for(const parent of this.parents)parent.to=this.units;
  }
 }
}

export function markdownHeadings(source:string):Heading[]{
 const index=new HeadingReader();
 index.push(source,true);
 return index.headings;
}
