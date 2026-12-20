import {structureParser} from './structure.ts';
import type {ImageSpan} from './image-format.ts';
import type {WikiSpan} from './wikilinks.ts';
export type MarkdownReference={kind:'asset';id:string;href:string;from:number;to:number}|{kind:'note';href:string;from:number;to:number};
export const referenceTitle=(value:string)=>/^rf-(asset):([0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12})$/.exec(value);
export const escapeCaption=(value:string)=>value.replace(/[\\[\]]/g,'\\$&').replace(/[\r\n]/g,' ');
export const referenceMarkdown=(id:string,label:string,href:string,image=false)=>(image?'!':'')+'['+escapeCaption(label)+']('+href+' "rf-asset:'+id+'")';
export function relativeReference(from:string,to:string):string{
 const base=from.split('/').slice(0,-1),target=to.split('/');while(base.length&&target.length&&base[0]===target[0]){base.shift();target.shift();}
 return [...base.map(()=>'..'),...target].map(part=>encodeURIComponent(part).replace(/[!'()*]/g,char=>'%'+char.charCodeAt(0).toString(16).toUpperCase())).join('/');
}
export function resolveRelative(from:string,href:string):string|null{
 if(!href||href.length>2048||/^(?:[a-z][a-z0-9+.-]*:|\/|\\)/i.test(href)||/[\\\u0000-\u0020]/.test(href))return null;
 const parts=from.split('/').slice(0,-1);try{for(const raw of href.split('#')[0].split('/')){const part=decodeURIComponent(raw);if(/[\\/\u0000-\u001f]/.test(part))return null;if(part==='..'){if(!parts.length)return null;parts.pop();}else if(part!=='.'&&part!=='')parts.push(part);}}catch{return null;}return parts.join('/');
}
export function markdownReferences(source:string):MarkdownReference[]{
 if(source.length>1048576)throw Error('notes_reference_limit');if(!source.includes('[[')&&!source.includes('"rf-asset:'))return [];
 const refs:MarkdownReference[]=[],text=source.replace(/\r\n?/g,'\n'),starts=[0],original=[0];for(let i=0;i<text.length;i++)if(text[i]==='\n')starts.push(i+1);for(const match of source.matchAll(/\r\n?|\n/g))original.push(match.index+match[0].length);
 const offset=(pos:number)=>{let lo=0,hi=starts.length;while(lo+1<hi){const mid=(lo+hi)>>1;if(starts[mid]<=pos)lo=mid;else hi=mid;}return original[lo]+pos-starts[lo];};
 const tokens=structureParser.parse(text,{});let row:readonly [number,number]|null=null,rowAt=0;
 for(const token of tokens){
  if(token.type==='tr_open'&&token.map){row=token.map;rowAt=starts[row[0]];}if(token.type==='tr_close')row=null;
  if(token.type!=='inline'||!token.children?.length||!token.map&&!row)continue;
  const found:MarkdownReference[]=[];for(const child of token.children){const wiki=child.type==='rf_wikilink'?child.meta?.wiki as WikiSpan|undefined:undefined;if(wiki)found.push({kind:'note',href:wiki.target,from:wiki.from,to:wiki.to});}
  for(const child of token.children){const image=child.type==='image'?child.meta?.image as ImageSpan|undefined:undefined,title=referenceTitle(String(child.attrGet('title')??''));if(image?.srcFrom!==undefined&&image.srcTo!==undefined&&title)found.push({kind:'asset',id:title[2],href:String(child.attrGet('src')??''),from:image.srcFrom,to:image.srcTo});}
  const valid=new Set(token.children.flatMap(child=>{const title=referenceTitle(String(child.attrGet('title')??''));return title&&['link_open','image'].includes(child.type)&&!(child.type==='image'&&(child.meta?.image as ImageSpan|undefined)?.srcFrom!==undefined)?[JSON.stringify([title[2],child.attrGet(child.type==='image'?'src':'href')])]:[];}));
  if(valid.size){const masked=token.content.replace(/(\x60+)([\s\S]*?)\1(?!\x60)/g,match=>' '.repeat(match.length)),pattern=/!?\[(?:\\.|[^\]\\\r\n])*\]\(([^\s()]+)\s+"rf-asset:([0-9a-f-]{36})"\)/g;
   for(const match of masked.matchAll(pattern)){if((token.content.slice(0,match.index).match(/\\+$/)?.[0].length??0)%2||!valid.has(JSON.stringify([match[2],match[1]])))continue;const from=match.index!+match[0].lastIndexOf('](')+2;found.push({kind:'asset',id:match[2],href:match[1],from,to:from+match[1].length});}}
  if(!found.length&&token.map)continue;
  const span=token.map??row!,from=token.map?starts[span[0]]:rowAt,to=starts[span[1]]??text.length,wanted=new Set(found.flatMap(ref=>[ref.from,ref.to-1])),mapped=new Map<number,number>();let at=from,complete=true;
  for(let i=0;i<token.content.length;i++){const next=text.indexOf(token.content[i],at);if(next<0||next>=to){complete=false;break;}if(wanted.has(i))mapped.set(i,next);at=next+1;}if(!token.map)rowAt=at;if(!complete)continue;
  for(const ref of found){const from=mapped.get(ref.from),end=mapped.get(ref.to-1);if(from!==undefined&&end!==undefined)refs.push({...ref,from:offset(from),to:offset(end+1)});}
 }return refs.sort((a,b)=>a.from-b.from);
}
