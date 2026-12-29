import {utf8Length} from './markdown.ts';

export class ReferenceReader<T extends {from:number;to:number}> {
 readonly links:T[]=[];
 private text='';
 private fence='';
 private lineStart=true;
 private position:number;
 private through=0;
 constructor(offset:number,private readonly parse:(source:string)=>T[]){this.position=offset;}
 private flush(count:number,overlap=0){
  const source=this.text.slice(0,count+overlap);
  const end=this.position+utf8Length(source.slice(0,count));
  if(!this.fence&&(source.includes('[[')||source.includes('"rf-asset:'))){
   let offset=this.position,prior=0;
   for(const reference of this.parse(source)){
    if(reference.from>=count+(overlap?2:0))break;
    const from=offset+utf8Length(source.slice(prior,reference.from));
    const to=from+utf8Length(source.slice(reference.from,reference.to));
    if(from>=this.through){
     this.links.push({...reference,from,to});
     this.through=to;
    }
    prior=reference.to;
    offset=to;
   }
  }
  this.position=end;
  this.text=this.text.slice(count);
 }
 push(chunk:string,final=false){
  this.text+=chunk;
  const budget=32768,overlap=8192;
  while(this.text.length>=budget+overlap||final&&this.text.length){
   const span=this.text.slice(0,budget);
   const boundary=/^ {0,3}(\x60{3,}|~{3,})([^\r\n]*)(?:\r\n|\r|\n|$)/gm;
   let consumed=false;
   for(let match;(match=boundary.exec(span));){
    if(!match.index&&!this.lineStart)continue;
    if(boundary.lastIndex===span.length&&this.text.length>span.length&&!/[\r\n]$/.test(match[0]))break;
    const marker=match[1],close=!!this.fence&&marker.startsWith(this.fence)&&!match[2].trim();
    if(this.fence&&!close||!this.fence&&marker[0]==='\x60'&&match[2].includes('\x60'))continue;
    if(match.index)this.flush(match.index);
    this.fence=marker;
    this.flush(match[0].length);
    if(close)this.fence='';
    this.lineStart=consumed=true;
    break;
   }
   if(consumed)continue;
   if(final&&this.text.length<=budget){this.flush(this.text.length);break;}
   const line=Math.max(span.lastIndexOf('\n'),span.lastIndexOf('\r'));
   const cut=line>=0?line+1:budget-Number(/[\ud800-\udbff]$/.test(span));
   this.flush(cut,line<0?overlap:0);
   this.lineStart=line>=0;
  }
 }
}
