import { computed, Text, View, type ViewRef } from "nsh";
import { TextView, type TextViewImage } from "nsh/base";
import type { JSX } from "nsh/jsx-runtime";
import {isRelativeLink,isWebLink,wikiSpans} from "./references";
import {inlineCode,markdownBlocks} from "./structure";
import {trackImages,type MarkdownImage} from "./image-format";

export function linkedMarkdown(source:string) {
  const anchors:string[]=[];
  if(!source.includes("[["))return {source,anchors};
  let output="",at=0;
  for(const group of markdownBlocks(source)){
    if(group.kind==="codeBlock")continue;
    const inline=inlineCode(group.source);
    for(const link of wikiSpans(group.source)){
      const from=group.from+link.from,to=group.from+link.to;
      if(inline(link.from))continue;
      const label=link.label.replace(/[\\[\]]/g,"\\$&");
      output+=source.slice(at,from)+"["+label+"](reeflat-wiki:"+anchors.length+")";
      anchors.push(link.target);at=to;
    }
  }
  return {source:output+source.slice(at),anchors};
}
import {appearanceTokens} from "../native-appearance";
import {taskOffset} from "./tasks";
function preparePreview(value:string,code:boolean,definitions:string){
  if(code)return {images:[],anchors:[],tree:{blocks:[{type:"codeBlock" as const,code:value,wrap:true}]}};
  const tracked=trackImages(value),linked=linkedMarkdown(tracked.source);
  const source=linked.source+definitions;
  return {images:tracked.images,anchors:linked.anchors,tree:TextView.parse(source,{html:false,math:false,alerts:false})};
}
export function previewCache(){
  const cache=new Map<string,ReturnType<typeof preparePreview>>();
  return (source:string,code=false,references="")=>{
    const definitions=references&&source.includes("[")&&!references.includes(source)?"\n\n"+references:"";
    const key=(code?"c":"m")+source.length+":"+source+definitions;
    const found=cache.get(key);
    if(found)return found;
    const prepared=preparePreview(source,code,definitions);
    if(cache.size>=96)cache.delete(cache.keys().next().value!);
    cache.set(key,prepared);return prepared;
  };
}
export function bodyType(fontSize?:number,lineHeight?:number){
  const theme=appearanceTokens(),size=fontSize??parseFloat(theme["editor-font-size"]);
  return {fontSize:size,lineHeight:size*(lineHeight??parseFloat(theme["editor-line-height"])),fontFamily:theme["type-font-family"]};
}
export function Preview(props:{source:string;fontSize?:number;lineHeight?:number;cache?:ReturnType<typeof previewCache>;code?:boolean;definitions?:string;onTask?:(offset:number,checked:boolean)=>void;onHoverLink?:(target:string,origin:ViewRef,enter:boolean)=>void;onLink?:(target:string,wiki?:boolean)=>void;image?:(image:TextViewImage)=>JSX.Element;onImageContext?:(image:MarkdownImage,ref:ViewRef)=>void}){
  const parse=props.cache??previewCache();
  const document=computed(()=>parse(props.source,props.code,props.definitions));
  function open(url:string){const wiki=/^reeflat-wiki:(\d+)$/.exec(url);if(wiki){const target=document().anchors[Number(wiki[1])];if(target)props.onLink?.(target,true);}
    else if(isWebLink(url)||isRelativeLink(url)||url.startsWith("#"))props.onLink?.(url);}
  function rendered(){
    const {tree,anchors}=document();
    if(!props.onHoverLink||!anchors.length)return tree;
    return JSON.parse(JSON.stringify(tree,(_,value)=>{
      const match=value?.type==="link"&&/^reeflat-wiki:(\d+)$/.exec(value.url);
      if(!match||!anchors[+match[1]])return value;
      return {type:"custom",name:"wiki",attributes:{target:anchors[+match[1]]},text:TextView.plainText({blocks:[{type:"paragraph",content:value.content}]})};
    }));
  }
  const typography=computed(()=>bodyType(props.fontSize,props.lineHeight));
  return <View><TextView styles={{root:{...typography(),color:appearanceTokens()["editor-text"]},link:{color:appearanceTokens().accent},heading1:{fontSize:typography().fontSize*1.6,lineHeight:typography().lineHeight*4/3,fontWeight:600},heading2:{fontSize:typography().fontSize*16/15,lineHeight:typography().lineHeight*10/9,fontWeight:600}}} document={rendered()} renderCustom={node=>{
    const target=node.attributes?.target;
    let anchor:ViewRef;
    if(node.name!=="wiki"||!target)return <Text>{node.text??""}</Text>;
    return <View ref={ref=>anchor=ref} role="link" focusable onPress={()=>props.onLink?.(target,true)} onMouseEnter={()=>props.onHoverLink?.(target,anchor,true)} onMouseLeave={()=>props.onHoverLink?.(target,anchor,false)}><Text style={{color:appearanceTokens().accent}}>{node.text??target}</Text></View>;
  }} onTaskPress={event=>{if(!props.onTask)return;const offset=taskOffset(props.source,event.index,event.checked);if(offset!==undefined)props.onTask(offset,event.checked);}} options={{html:false,math:false,alerts:false}} links="report" onLinkPress={press=>open(press.url)}
    renderImage={image=>{
      const matched=/^reeflat-image:(\d+)$/.exec(image.src), tracked=matched?document().images[Number(matched[1])]:undefined;
      const shown=tracked?{src:tracked.src,alt:tracked.alt,title:tracked.title,width:tracked.width,height:tracked.height}:image;
      const content=props.image&&(isWebLink(shown.src)||isRelativeLink(shown.src))?props.image(shown):<Text>{shown.alt??""}</Text>;
      if(!tracked)return content;
      let origin:ViewRef;
      return <View ref={node=>origin=node} style={{paddingHorizontal:4,marginBottom:8,alignSelf:tracked.align==="right"?"flex-end":tracked.align==="center"?"center":"flex-start"}}
        onContextMenu={()=>props.onImageContext?.(tracked,origin)}>{content}</View>;
    }} /></View>;
}
