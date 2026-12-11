import type MarkdownIt from 'markdown-it';
type Parser=InstanceType<typeof MarkdownIt>;
type Token=ReturnType<Parser['parse']>[number];
export type ImageAlignment='left'|'center'|'right';
export interface ImageSpan {from:number;to:number;srcFrom?:number;srcTo?:number}
export interface MarkdownImage extends ImageSpan {src:string;alt:string;title:string;width?:number;height?:number;align?:ImageAlignment;token:Token}
const alignStyles:Record<ImageAlignment,string>={left:'display:block;margin-left:0;margin-right:auto',center:'display:block;margin-left:auto;margin-right:auto',right:'display:block;margin-left:auto;margin-right:0'};
export const imageDimension=(value:string)=>/^[1-9][0-9]{0,4}$/.test(value)&&Number(value)<=32768?Number(value):undefined;
export function imageSyntax(parser:Parser){
 // Observe the following built-in image rule, retaining its full Markdown syntax.
 const track:Parameters<typeof parser.inline.ruler.before>[2]=(state,silent)=>{
  if(state.src.slice(state.pos,state.pos+2)!=='![')return false;
  const rules=parser.inline.ruler.getRules(''),next=rules[rules.indexOf(track)+1],from=state.pos,index=state.tokens.length;
  if(!next||next===track||!next(state,silent))return false;
  const token=!silent?state.tokens.slice(index).find(token=>token.type==='image'):undefined;if(token)token.meta={...token.meta,image:{from,to:state.pos}};
  return true;
 };
 parser.inline.ruler.before('image','rf-image-source',track);
 parser.inline.ruler.before('html_inline','rf-image-html',(state,silent)=>{
  const from=state.pos;if(state.src.slice(from,from+4).toLowerCase()!=='<img')return false;
  const match=/^<img\s+((?:[^<>"']|"[^"\r\n]*"|'[^'\r\n]*')*)\/?\s*>/i.exec(state.src.slice(from,Math.min(state.posMax,from+4096)));if(!match)return false;
  const attributes=match[1].replace(/\/\s*$/,''),values:Record<string,string>={},pattern=/\s*([a-z]+)\s*=\s*("([^"]*)"|'([^']*)')/igy;let at=0,srcFrom=0,srcTo=0;
  while(at<attributes.length){if(!attributes.slice(at).trim())break;pattern.lastIndex=at;const item=pattern.exec(attributes);if(!item||!['src','alt','title','width','height','style'].includes(item[1].toLowerCase()))return false;const key=item[1].toLowerCase();if(Object.hasOwn(values,key))return false;const raw=item[3]??item[4];values[key]=parser.utils.unescapeAll(raw);if(key==='src'){srcFrom=from+match[0].indexOf(attributes)+item.index+item[0].indexOf(item[2])+1;srcTo=srcFrom+raw.length;}at=pattern.lastIndex;}
  if(!values.src||['width','height'].some(key=>values[key]!==undefined&&!imageDimension(values[key])))return false;
  const style=values.style?.toLowerCase().replace(/\s/g,'').replace(/;$/,''),align=(Object.keys(alignStyles) as ImageAlignment[]).find(key=>alignStyles[key]===style);if(style!==undefined&&!align)return false;
  if(!silent){const token=state.push('image','img',0);token.attrs=Object.entries(values);token.children=[];const text=new state.Token('text','',0);text.content=values.alt??'';token.children.push(text);token.meta={image:{from,to:from+match[0].length,srcFrom,srcTo},align};}
  state.pos=from+match[0].length;return true;
 });
}
export function imageSpans(source:string,tokens:Token[]):MarkdownImage[]{
 const starts=[0];for(let i=0;i<source.length;i++)if(source[i]==='\n')starts.push(i+1);
 const images:MarkdownImage[]=[];let row:readonly [number,number]|null=null,rowAt=0;
 for(const token of tokens){
  if(token.type==='tr_open'&&token.map){row=token.map;rowAt=starts[row[0]];}if(token.type==='tr_close')row=null;
  if(token.type!=='inline'||!token.children||!token.map&&!row)continue;
  const span=token.map??row!,limit=starts[span[1]]??source.length,map:number[]=[];let at=token.map?starts[span[0]]:rowAt;
  for(let i=0;i<token.content.length;i++){const next=source.indexOf(token.content[i],at);if(next<0||next>=limit)break;map.push(next);at=next+1;}if(!token.map)rowAt=at;
  if(map.length!==token.content.length)continue;
  for(const child of token.children){const meta=child.type==='image'?child.meta?.image as ImageSpan|undefined:undefined;if(!meta||map[meta.from]===undefined||map[meta.to-1]===undefined)continue;
   images.push({from:map[meta.from],to:map[meta.to-1]+1,src:String(child.attrGet('src')??''),alt:(child.children??[]).map(item=>item.content).join(''),title:String(child.attrGet('title')??''),width:imageDimension(String(child.attrGet('width')??'')),height:imageDimension(String(child.attrGet('height')??'')),align:child.meta?.align as ImageAlignment|undefined,token:child});
  }
 }return images;
}
export function formatImage(image:Pick<MarkdownImage,'src'|'alt'|'title'|'width'|'height'|'align'>):string{
 const escape=(value:string)=>value.replace(/&/g,'&amp;').replace(/"/g,'&quot;').replace(/</g,'&lt;').replace(/>/g,'&gt;').replace(/[\r\n]/g,' ');
 return '<img src="'+escape(image.src)+'" alt="'+escape(image.alt)+'"'+(image.title?' title="'+escape(image.title)+'"':'')+(image.width?' width="'+image.width+'"':'')+(image.height?' height="'+image.height+'"':'')+(image.align?' style="'+alignStyles[image.align]+'"':'')+'>';
}
