import { TextView } from "nsh/base";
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

function line(source:string,from:number){
  const newline=source.indexOf("\n",from),to=newline<0?source.length:newline;
  return {from,to,text:source.slice(from,to)};
}

function scan(source:string,start:number){
  let first=line(source,start);
  while(!first.text.trim()&&first.to<source.length)first=line(source,first.to+1);
  if(!first.text.trim())return;
  const fence=opening.exec(first.text),list=item.test(first.text),defines=definition.test(first.text);
  let to=first.to,kind="paragraph";
  if(fence){
    kind="codeBlock";
    const close=new RegExp("^ {0,3}"+fence[1][0]+"{"+fence[1].length+",}\\s*$");
    while(to<source.length){
      const next=line(source,to+1);to=next.to;
      if(close.test(next.text))break;
    }
  }else if(heading.test(first.text))kind="heading";
  else{
    if(/^ {4}|^\t/.test(first.text))kind="codeBlock";
    while(to<source.length){
      let next=line(source,to+1);
      if(!next.text.trim()){
        if(!list&&!defines&&kind!=="codeBlock")break;
        while(!next.text.trim()&&next.to<source.length)next=line(source,next.to+1);
        if(!next.text.trim()||!(list&&item.test(next.text)||/^(?: {2}|\t)/.test(next.text)))break;
      }
      if(opening.test(next.text)||heading.test(next.text)||definition.test(next.text))break;
      if(to===first.to&&kind==="paragraph"&&!list){
        if(/^ {0,3}(?:=+|-+)\s*$/.test(next.text)){kind="heading";to=next.to;break;}
        if(first.text.includes("|")&&divider.test(next.text))kind="table";
      }
      if(kind==="table"&&!next.text.includes("|"))break;
      to=next.to;
    }
  }
  return {from:first.from,to,kind,defines};
}

function pageStart(page:Page){return page.rows[0].from+page.shift;}

export class BlockDirectory {
  readonly length:number;
  private readonly definitions=new Map<string,string>();
  private readonly pages:Page[]=[];
  constructor(readonly source:string,old?:BlockDirectory,edit?:Delta){
    const prior=old?.pages??[];
    const shift=edit?edit.inserted.length-edit.removed.length:0;
    const start=edit?Math.max(0,floorIndex(prior.length,i=>pageStart(prior[i])<edit.from)-1):0;
    let count=0,cursor=0,rejoin=start,page:Page|undefined;
    const reuse=(entry:Page,delta:number)=>{
      this.pages.push({...entry,index:count,shift:entry.shift+delta});
      count+=entry.rows.length;
    };
    while(cursor<start)reuse(prior[cursor++],0);
    let from=start?pageStart(prior[start]):0;
    const changed=edit?edit.from+edit.inserted.length:0;
    while(from<source.length){
      const block=scan(source,from);if(!block)break;
      while(rejoin<prior.length&&pageStart(prior[rejoin])+shift<block.from)rejoin++;
      if(edit&&block.from>=changed&&rejoin<prior.length&&pageStart(prior[rejoin])+shift===block.from){
        while(rejoin<prior.length)reuse(prior[rejoin++],shift);
        break;
      }
      const value=source.slice(block.from,block.to);
      if(!page||page.rows.length>=128){
        page={index:count,shift:0,rows:[],definitions:[]};this.pages.push(page);
      }
      if(block.defines&&block.kind!=="codeBlock")page.definitions.push(value);
      for(let at=block.from;at<block.to;){
        let to=block.to;
        const window=to-at>8192&&(block.kind==="codeBlock"||block.kind==="paragraph");
        if(window){
          to=at+4096;
          const split=source.slice(at+1025,to).lastIndexOf("\n");
          if(split>=0)to=at+1026+split;
          if(/[\uD800-\uDBFF]/.test(source[to-1]))to--;
        }
        const priorOffset=edit&&at<edit.from?at:at>=changed?at-shift:-1;
        const previous=priorOffset>=0?old?.block(priorOffset):undefined;
        const id=previous?.from===priorOffset?previous.id:++sequence;
        page.rows.push({from:at,to,kind:block.kind,id,source:to===block.to&&at===block.from?value:source.slice(at,to),continued:window||at!==block.from});
        count++;at=to;
      }
      from=block.to+1;
    }
    this.length=count;
    for(const entry of this.pages)for(const definition of entry.definitions){
      const name=definition.slice(definition.indexOf("[")+1,definition.indexOf("]")).toLowerCase();
      if(!this.definitions.has(name))this.definitions.set(name,definition);
    }
  }
  references(value:string){
    if(!this.definitions.size||!value.includes("["))return "";
    const definitions=new Set<string>();
    for(const match of value.matchAll(/\[([^\]\n]{1,999})\]/g)){
      const entry=this.definitions.get(match[1].toLowerCase());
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
    return {length:Math.max(0,end-start),at:(index:number)=>this.at(start+index)};
  }
  outside(from:number,to:number,after:boolean){
    const before=this.index(from-1);
    const last=this.index(to);
    const start=last<0?0:this.at(last).to<=to?last+1:last;
    const slice=after?this.range(start,this.length):this.range(0,before+1);
    return {length:slice.length,at:(i:number)=>{
      const row=slice.at(i);
      if(after&&row.from<to)return {...row,from:to,source:this.source.slice(to,row.to)};
      if(!after&&row.to>from)return {...row,to:from,source:this.source.slice(row.from,from)};
      return row;
    }};
  }
  headings(){
    const headings:Heading[]=[],parents:Heading[]=[];
    for(const page of this.pages)for(const row of page.rows){
      if(row.kind!=="heading")continue;
      const from=row.from+page.shift;
      const match=/^ {0,3}(#{1,6})(?:\s+|$)(.*)/.exec(row.source);
      const level=match?match[1].length:row.source.split("\n")[1].trim()[0]==="="?1:2;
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
