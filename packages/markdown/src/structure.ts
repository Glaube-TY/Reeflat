import MarkdownIt from 'markdown-it';
import {imageSyntax} from './image-format.ts';
import {wikilinks} from './wikilinks.ts';

export const structureParser=new MarkdownIt({html:false,maxNesting:32}).use(wikilinks).use(imageSyntax);
export interface Heading {from:number;end:number;to:number;level:number;text:string}
export function markdownHeadings(source:string):Heading[]{
 if(source.length>65536)return [];
 const text=source.replace(/\r\n?/g,'\n'),starts=[0],headings:Heading[]=[];
 for(let i=0;i<text.length;i++)if(text[i]==='\n')starts.push(i+1);
 const tokens=structureParser.parse(text,{});
 for(let i=0;i<tokens.length;i++){const token=tokens[i];if(token.type!=='heading_open'||token.level!==0||!token.map)continue;
  const inline=tokens[i+1],title=(inline?.children??[]).filter(child=>['text','code_inline','image','softbreak','rf_wikilink'].includes(child.type)).map(child=>child.type==='softbreak'?' ':child.content).join('');
  headings.push({from:starts[token.map[0]],end:starts[token.map[1]]??text.length,to:text.length,level:Number(token.tag.slice(1)),text:title.slice(0,256)});
 }
 for(let i=0;i<headings.length;i++)headings[i].to=headings.slice(i+1).find(next=>next.level<=headings[i].level)?.from??text.length;
 return headings;
}
