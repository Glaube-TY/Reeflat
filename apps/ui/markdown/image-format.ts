import {markdownBlocks} from "./structure";
export type ImageAlignment='left'|'center'|'right';
export interface ImageSpan {from:number;to:number;srcFrom?:number;srcTo?:number}
export interface MarkdownImage extends ImageSpan {src:string;alt:string;title:string;width?:number;height?:number;align?:ImageAlignment}
const alignStyles:Record<ImageAlignment,string>={left:'display:block;margin-left:0;margin-right:auto',center:'display:block;margin-left:auto;margin-right:auto',right:'display:block;margin-left:auto;margin-right:0'};
export const imageDimension=(value:string)=>/^[1-9][0-9]{0,4}$/.test(value)&&Number(value)<=32768?Number(value):undefined;

function decoded(value:string){
 return value.replace(/&(amp|quot|lt|gt|apos|#39);/g,(_,name:string)=>({amp:"&",quot:'"',lt:"<",gt:">",apos:"'","#39":"'"}[name]??""))
  .replace(/\\([\\[\]()'"])/g,"$1");
}
export function imageSpans(source:string):MarkdownImage[]{
 const images:MarkdownImage[]=[];
 for(const block of markdownBlocks(source)){
  if(block.kind==="codeBlock")continue;
  const pattern=/<img\s+((?:[^<>"'\r\n]|"[^"\r\n]*"|'[^'\r\n]*'){1,4090})\/?\s*>|!\[((?:\\.|[^\]\\\r\n]){0,512})\]\(\s*(<[^>\r\n]{1,2048}>|(?:\\.|[^\s)\\]){1,2048})(?:\s+["']([^"'\r\n]{0,512})["'])?\s*\)/gi;
  for(const match of block.source.matchAll(pattern)){
   const from=block.from+match.index!,to=from+match[0].length;
   const prefix=block.source.slice(0,match.index);
   if(/(^|[^\\])(?:\\\\)*\\$/.test(prefix))continue;
   const code=prefix.match(/(?<!\\)\x60+/g)??[];
   let open=0;for(const marker of code){if(open===marker.length)open=0;else if(open===0)open=marker.length;}
   if(open)continue;
   if(match[1]===undefined){
    const href=match[3].startsWith("<")?match[3].slice(1,-1):match[3];
    images.push({from,to,src:decoded(href),alt:decoded(match[2]),title:decoded(match[4]??"")});
    continue;
   }
   const attributes=match[1].replace(/\/\s*$/,""),values:Record<string,string>=Object.create(null);
   const attribute=/\s*([a-z]+)\s*=\s*(?:"([^"]*)"|'([^']*)')/igy;
   let at=0,valid=true;
   while(at<attributes.length&&attributes.slice(at).trim()){
    attribute.lastIndex=at;const pair=attribute.exec(attributes);
    if(!pair){valid=false;break;}
    const name=pair[1].toLowerCase();
    if(!["src","alt","width","height","title","style"].includes(name)||Object.hasOwn(values,name)){valid=false;break;}
    values[name]=decoded(pair[2]??pair[3]);at=attribute.lastIndex;
   }
   if(!valid||!values.src||["width","height"].some(key=>values[key]!==undefined&&!imageDimension(values[key])))continue;
   const style=values.style?.toLowerCase().replace(/\s/g,"").replace(/;$/,"");
   const align=(Object.keys(alignStyles) as ImageAlignment[]).find(key=>alignStyles[key]===style);
   if(style!==undefined&&!align)continue;
   images.push({from,to,src:values.src,alt:values.alt??"",title:values.title??"",width:imageDimension(values.width),height:imageDimension(values.height),align});
  }
 }
 return images;
}
export function trackImages(source:string){
 const images=imageSpans(source);
 let cursor=0,encoded="";
 for(const [index,image] of images.entries()){
  encoded+=source.slice(cursor,image.from)+"!["+image.alt.replace(/[\\[\]]/g,"\\$&")+"](reeflat-image:"+index+")";
  cursor=image.to;
 }
 return {source:encoded+source.slice(cursor),images};
}

export function formatImage(image:Pick<MarkdownImage,'src'|'alt'|'title'|'width'|'height'|'align'>):string{
 const escape=(value:string)=>value.replace(/&/g,'&amp;').replace(/"/g,'&quot;').replace(/</g,'&lt;').replace(/>/g,'&gt;').replace(/[\r\n]/g,' ');
 return '<img src="'+escape(image.src)+'" alt="'+escape(image.alt)+'"'+(image.title?' title="'+escape(image.title)+'"':'')+(image.width?' width="'+image.width+'"':'')+(image.height?' height="'+image.height+'"':'')+(image.align?' style="'+alignStyles[image.align]+'"':'')+'>';
}
