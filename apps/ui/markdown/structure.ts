import { TextView } from "nsh/base";
import {sourceLines} from "./source";

export interface BlockSpan {from:number;to:number;source:string;kind:string}
export interface Heading {from:number;end:number;to:number;level:number;text:string}
export const previewLimit=65536;

export function markdownBlocks(source:string):BlockSpan[] {
  if(source.length>previewLimit)return [];
  const lines=sourceLines(source), blocks:BlockSpan[]=[];
  for(let index=0;index<lines.length;){
    if(!lines[index].text.trim()){index++;continue;}
    const start=index++, opening=/^ {0,3}(`{3,}|~{3,})/.exec(lines[start].text);
    if(opening){
      const close=new RegExp("^ {0,3}"+opening[1][0]+"{"+opening[1].length+",}\\s*$");
      while(index<lines.length){if(close.test(lines[index++].text))break;}
    } else if(!/^ {0,3}#{1,6}(?:\s|$)/.test(lines[start].text)){
      while(index<lines.length&&lines[index].text.trim()&&!/^ {0,3}(?:`{3,}|~{3,}|#{1,6}(?:\s|$))/.test(lines[index].text))index++;
    }
    const from=lines[start].from,to=lines[index-1].to, slice=source.slice(from,to);
    const document=TextView.parse(slice,{html:false,math:false,alerts:false});
    blocks.push({from,to,source:slice,kind:document.blocks[0]?.type??"paragraph"});
  }
  return blocks;
}

export function markdownHeadings(source:string):Heading[] {
  const headings:Heading[]=[];
  for(const group of markdownBlocks(source)){
    if(group.kind!=="heading")continue;
    const document=TextView.parse(group.source,{html:false,math:false,alerts:false});
    const first=document.blocks[0];
    if(first?.type==="heading")headings.push({from:group.from,end:Math.min(source.length,group.to+1),to:source.length,level:first.level,text:TextView.plainText({blocks:[first]}).slice(0,256)});
  }
  headings.forEach((entry,index)=>entry.to=headings.slice(index+1).find(next=>next.level<=entry.level)?.from??source.length);
  return headings;
}
