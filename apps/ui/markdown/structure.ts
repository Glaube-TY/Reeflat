import { TextView } from "nsh/base";
import type { ReadonlyListSource } from "nsh";
export interface BlockSpan {from:number;to:number;source:string;kind:string;id:number;continued?:boolean}
export interface Heading {from:number;end:number;to:number;level:number;text:string;id:number;children:boolean}
type Page={index:number;shift:number;rows:BlockSpan[];definitions:string[]};
type Delta={from:number;removed:string;inserted:string};
const opening=/^ {0,3}(`{3,}|~{3,})/;
const heading=/^ {0,3}#{1,6}(?:\s|$)/;
const item=/^ {0,3}(?:[-+*]|\d+[.)])\s/;
const definition=/^ {0,3}\[[^\]\n]+\]:/;
const divider=/^\s*\|?\s*:?-+:?\s*(?:\|\s*:?-+:?\s*)*\|?\s*$/;
let sequence=0;

export function floorIndex(length:number,includes:(index:number)=>boolean) {
  let low=-1,high=length;
  while(low+1<high){
    const middle=(low+high)>>>1;
    if(includes(middle))low=middle;else high=middle;
  }
  return low;
}

type Parsed={from:number;to:number;kind:string;defines:boolean};

function scanner(deliver:(block:Parsed)=>void){
  let block:Parsed|undefined,close:RegExp|undefined,list=false,blank=false,firstEnd=0,pipe=false;
  function finish(){
    if(block)deliver(block);
    block=undefined;close=undefined;blank=false;
  }
  function line(text:string,from:number){
    const to=from+text.length;
    if(block&&close){
      block.to=to;
      if(close.test(text))finish();
      return;
    }
    if(!text.trim()){
      if(block&&(list||block.defines||block.kind==="codeBlock"))blank=true;else finish();
      return;
    }
    const fence=opening.exec(text),title=heading.test(text),defines=definition.test(text);
    if(block){
      if(fence||title||defines||blank&&!(list&&item.test(text)||/^(?: {2}|\t)/.test(text)))finish();
      else{
        if(block.to===firstEnd&&block.kind==="paragraph"&&!list){
          if(/^ {0,3}(?:=+|-+)\s*$/.test(text)){block.kind="heading";block.to=to;finish();return;}
          if(pipe&&divider.test(text))block.kind="table";
        }
        if(block.kind==="table"&&!text.includes("|"))finish();
        else{blank=false;block.to=to;return;}
      }
    }
    firstEnd=to;list=item.test(text);pipe=text.includes("|");
    const kind=fence||/^ {4}|^\t/.test(text)?"codeBlock":title?"heading":"paragraph";
    block={from,to,kind,defines};
    if(fence)close=new RegExp("^ {0,3}"+fence[1][0]+"{"+fence[1].length+",}\\s*$");
    if(title)finish();
  }
  return {line,finish};
}

function scan(source:string,start:number){
  let found:Parsed|undefined;
  const parser=scanner(block=>found??=block);
  for(let at=start;at<source.length&&!found;){
    const newline=source.indexOf("\n",at),end=newline<0?source.length:newline;
    parser.line(source.slice(at,end),at);at=end+1;
  }
  parser.finish();
  return found;
}

function appendBlock(page:Page,block:Parsed,value:string,identity?:(offset:number)=>number){
  if(block.defines&&block.kind!=="codeBlock")page.definitions.push(value);
  for(let at=0;at<value.length;){
    let to=value.length;
    const sliced=to-at>8192;
    if(sliced){
      to=at+4096;
      const split=value.slice(at+1025,to).lastIndexOf("\n");
      if(split>=0)to=at+1026+split;
      while(to>at+1024&&(/[\uDC00-\uDFFF]/.test(value[to])||value[to-1]==="\r"&&value[to]==="\n"||
        /[\u200d]/.test(value[to-1])||/^[\p{M}\u200d\u{1f3fb}-\u{1f3ff}]/u.test(value.slice(to,to+2))))to--;
      if(/[\uDC00-\uDFFF]/.test(value[to]))to--;
    }
    const from=block.from+at;
    page.rows.push({from,to:block.from+to,kind:at&&block.kind==="heading"?"paragraph":block.kind,
      id:identity?.(from)??++sequence,source:value.slice(at,to),continued:sliced||at!==0});
    at=to;
  }
}

export function streamedDirectory(){
  const pages:Page[]=[],parts:string[]=[],line:string[]=[];
  let length=0,unit=0,lineStart=0,partIndex=0,partStart=0,finished=false;
  const parser=scanner(block=>{
    while(partStart+parts[partIndex].length<=block.from)partStart+=parts[partIndex++].length;
    let end=partStart,index=partIndex;
    while(end<block.to)end+=parts[index++].length;
    const value=index===partIndex+1?parts[partIndex]:parts.slice(partIndex,index).join("");
    let page=pages.at(-1);
    if(!page||page.rows.length>=128){page={index:length,shift:0,rows:[],definitions:[]};pages.push(page);}
    appendBlock(page,block,value.slice(block.from-partStart,block.to-partStart));
    length=page.index+page.rows.length;
  });
  return (text:string,done:boolean)=>{
    if(finished)throw Error("directory complete");
    if(text)parts.push(text);
    let start=0;
    for(let end=text.indexOf("\n");end>=0;end=text.indexOf("\n",start)){
      line.push(text.slice(start,end));parser.line(line.join(""),lineStart);line.length=0;
      start=end+1;lineStart=unit+start;
    }
    if(start<text.length)line.push(text.slice(start));
    unit+=text.length;
    if(!done)return;
    finished=true;
    if(line.length)parser.line(line.join(""),lineStart);
    parser.finish();
    return new BlockDirectory(parts.join(""),undefined,undefined,pages);
  };
}

function pageStart(page:Page){return page.rows[0].from+page.shift;}

type Portion={start:number;length:number;single?:BlockSpan};
type Continuity={version:number;prefix:number;suffix:number};
type Prior=readonly BlockSpan[]|ReadonlyListSource<BlockSpan>;
export type BlockSplice=readonly [number,number,number];

export class BlockRows {
  readonly length:number;
  constructor(readonly catalog:BlockDirectory,readonly portions:readonly Portion[]){
    this.length=portions.reduce((total,part)=>total+part.length,0);
  }
  private cursor(index:number){
    for(const part of this.portions){
      if(index<part.length)return {part,index};
      index-=part.length;
    }
    throw RangeError("block index");
  }
  at(index:number){
    const {part,index:offset}=this.cursor(index);
    return part.single??this.catalog.at(part.start+offset);
  }
  index(offset:number){return floorIndex(this.length,i=>this.at(i).from<=offset);}
  spliceFrom(previous:Prior):BlockSplice|undefined{
    const old=previous instanceof BlockDirectory?previous.range(0,previous.length):previous;
    if(!(old instanceof BlockRows))return;
    const same=this.catalog===old.catalog,proof=this.catalog.previous;
    if(!same&&proof?.version!==old.catalog.version)return;
    const match=(i:number,j:number,back:boolean)=>{
      const left=this.cursor(i),right=old.cursor(j);
      if(!left.part.single&&!right.part.single){
        const a=left.part.start+left.index,b=right.part.start+right.index;
        const head=same?this.catalog.length:proof!.prefix,tail=same?0:proof!.suffix;
        let common=0;
        if(a===b&&a<head)common=back?a+1:head-a;
        else if(this.catalog.length-a===old.catalog.length-b&&a>=this.catalog.length-tail)
          common=back?a+1-this.catalog.length+tail:this.catalog.length-a;
        if(common>0)return Math.min(common,back?left.index+1:left.part.length-left.index,back?right.index+1:right.part.length-right.index);
      }
      const a=this.at(i),b=old.at(j);
      return a.id===b.id&&a.kind===b.kind&&a.continued===b.continued&&a.source===b.source&&a.to-a.from===b.to-b.from?1:0;
    };
    const limit=Math.min(this.length,old.length);
    let prefix=0,suffix=0,step=0;
    while(prefix<limit&&(step=match(prefix,prefix,false)))prefix+=step;
    while(prefix+suffix<limit&&(step=match(this.length-1-suffix,old.length-1-suffix,true)))suffix+=Math.min(step,limit-prefix-suffix);
    if(prefix===this.length&&prefix===old.length)return [0,0,0];
    return [prefix,old.length-prefix-suffix,this.length-prefix-suffix];
  }
}

export class BlockDirectory {
  readonly length:number;
  readonly version=++sequence;
  readonly previous?:Continuity;
  private readonly definitions=new Map<string,string>();
  private readonly pages:Page[]=[];
  constructor(readonly source:string,old?:BlockDirectory,edit?:Delta,prepared?:Page[]|BlockDirectory){
    if(prepared instanceof BlockDirectory&&prepared.source===source&&old){
      let prefix=0;
      while(prefix<old.length&&prefix<prepared.length){
        const a=old.at(prefix),b=prepared.at(prefix);
        if(a.from!==b.from||a.to!==b.to||a.kind!==b.kind||a.source!==b.source||a.continued!==b.continued)break;
        prefix++;
      }
      this.length=prepared.length;this.definitions=prepared.definitions;
      this.pages=prepared.pages.map(page=>page.index>=prefix?page:{...page,rows:page.rows.map((row,i)=>page.index+i<prefix?{...row,id:old.at(page.index+i).id}:row)});
      this.previous={version:old.version,prefix,suffix:0};
      return;
    }
    if(Array.isArray(prepared)){
      this.pages=prepared;
      const last=prepared.at(-1);
      this.length=last?last.index+last.rows.length:0;
      this.collectDefinitions();
      return;
    }
    const prior=old?.pages??[];
    const shift=edit?edit.inserted.length-edit.removed.length:0;
    const start=edit?Math.max(0,floorIndex(prior.length,i=>pageStart(prior[i])<edit.from)-1):0;
    let count=0,cursor=0,rejoin=start,page:Page|undefined;
    const reuse=(entry:Page,delta:number)=>{
      this.pages.push({...entry,index:count,shift:entry.shift+delta});
      count+=entry.rows.length;
    };
    while(cursor<start)reuse(prior[cursor++],0);
    const prefix=count;
    let suffix=0;
    let from=start?pageStart(prior[start]):0;
    const changed=edit?edit.from+edit.inserted.length:0;
    while(from<source.length){
      const block=scan(source,from);if(!block)break;
      while(rejoin<prior.length&&pageStart(prior[rejoin])+shift<block.from)rejoin++;
      if(edit&&block.from>=changed&&rejoin<prior.length&&pageStart(prior[rejoin])+shift===block.from){
        suffix=old!.length-prior[rejoin].index;
        while(rejoin<prior.length)reuse(prior[rejoin++],shift);
        break;
      }
      if(!page||page.rows.length>=128){
        page={index:count,shift:0,rows:[],definitions:[]};this.pages.push(page);
      }
      appendBlock(page,block,source.slice(block.from,block.to),at=>{
        const priorOffset=edit&&at<edit.from?at:at>=changed?at-shift:-1;
        const previous=priorOffset>=0?old?.block(priorOffset):undefined;
        return previous?.from===priorOffset?previous.id:++sequence;
      });
      count=page.index+page.rows.length;
      from=block.to+1;
    }
    this.length=count;
    if(old&&edit)this.previous={version:old.version,prefix,suffix};
    this.collectDefinitions();
  }
  private collectDefinitions(){
    for(const entry of this.pages)for(const definition of entry.definitions){
      const name=definition.slice(definition.indexOf("[")+1,definition.indexOf("]")).toLowerCase();
      if(!this.definitions.has(name))this.definitions.set(name,definition);
    }
  }
  slide(text:string,shift:number){
    const a=Math.max(0,-shift),b=Math.max(0,shift);
    const length=Math.min(this.source.length-a,text.length-b);
    if(!shift||length<=0||a&&a+length!==this.source.length||b&&b+length!==text.length)return;
    const overlap=this.source.slice(a,a+length);
    if(!text.startsWith(overlap,b))return;
    const shared=overlap===this.source?this:new BlockDirectory(overlap,this,
      a?{from:0,removed:this.source.slice(0,a),inserted:""}:{from:length,removed:this.source.slice(length),inserted:""});
    const next=overlap===text?shared:new BlockDirectory(text,shared,
      b?{from:0,removed:"",inserted:text.slice(0,b)}:{from:length,removed:"",inserted:text.slice(length)});
    return {shared,next};
  }
  references(value:string,external?:ReadonlyMap<string,string>){
    if((!this.definitions.size&&!external?.size)||!value.includes("["))return "";
    const definitions=new Set<string>();
    for(const match of value.matchAll(/\[([^\]\n]{1,999})\]/g)){
      const key=match[1].toLowerCase();
      const entry=this.definitions.get(key)??external?.get(key.trim().replace(/\s+/g," "));
      if(entry&&entry!==value)definitions.add(entry);
    }
    return [...definitions].join("\n\n");
  }
  at(index:number):BlockSpan{
    const page=this.pages[floorIndex(this.pages.length,i=>this.pages[i].index<=index)];
    const row=page.rows[index-page.index];
    return page.shift?{...row,from:row.from+page.shift,to:row.to+page.shift}:row;
  }
  index(offset:number){return floorIndex(this.length,i=>this.at(i).from<=offset);}
  block(offset:number){
    const index=this.index(offset);
    return index>=0?this.at(index):undefined;
  }
  range(start:number,end:number){
    return new BlockRows(this,[{start,length:Math.max(0,end-start)}]);
  }
  spliceFrom(previous:Prior){
    return this.range(0,this.length).spliceFrom(previous);
  }
  outside(from:number,to:number,after:boolean){
    const before=this.index(from-1);
    const last=this.index(to);
    const start=last<0?0:this.at(last).to<=to?last+1:last;
    if(after&&start<this.length){
      const row=this.at(start);
      if(row.from<to)return new BlockRows(this,[{start,length:1,single:{...row,from:to,source:this.source.slice(to,row.to)}},{start:start+1,length:this.length-start-1}]);
    }
    if(!after&&before>=0){
      const row=this.at(before);
      if(row.to>from)return new BlockRows(this,[{start:0,length:before},{start:before,length:1,single:{...row,to:from,source:this.source.slice(row.from,from)}}]);
    }
    return after?this.range(start,this.length):this.range(0,before+1);
  }
  live(from:number,to:number,slot:BlockSpan){
    const left=this.outside(from,to,false),right=this.outside(from,to,true);
    return new BlockRows(this,[...left.portions,{start:left.length,length:1,single:slot},...right.portions]);
  }
  headings(){
    const headings:Heading[]=[],parents:Heading[]=[];
    for(const page of this.pages)for(const row of page.rows){
      if(row.kind!=="heading")continue;
      const from=row.from+page.shift;
      const match=/^ {0,3}(#{1,6})(?:\s+|$)(.*)/.exec(row.source);
      const level=match?match[1].length:row.source.split("\n")[1]?.trim()[0]==="="?1:2;
      let text=(match?match[2].replace(/\s+#+\s*$/,""):row.source.split("\n")[0]).trim();
      if(/[\[`*_~<&\\]/.test(text))text=TextView.plainText(TextView.parse(row.source,{html:false,math:false,alerts:false}));
      while(parents.length&&parents.at(-1)!.level>=level)parents.pop()!.to=from;
      if(parents.length)parents.at(-1)!.children=true;
      const heading={id:row.id,from,to:this.source.length,end:Math.min(this.source.length,row.to+page.shift+1),level,text:text.slice(0,256),children:false};
      parents.push(heading);headings.push(heading);
    }
    return headings;
  }
}

export function markdownBlocks(source:string):BlockSpan[]{
  const directory=new BlockDirectory(source);
  return Array.from({length:directory.length},(_,index)=>directory.at(index));
}

export function markdownHeadings(source:string){return new BlockDirectory(source).headings();}

export function inlineCode(source:string){
  const markers=/\x60+/g;
  let next=markers.exec(source),open=0;
  function escaped(at:number){
    let start=at;
    while(start>0&&source[start-1]==="\\")start--;
    return (at-start)%2===1;
  }
  return (at:number)=>{
    while(next&&next.index<at){
      if(open===next[0].length)open=0;
      else if(!open&&!escaped(next.index))open=next[0].length;
      next=markers.exec(source);
    }
    return !!open||escaped(at);
  };
}
