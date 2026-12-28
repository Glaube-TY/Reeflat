import {Text,openUrl} from "nsh";
import {TextView} from "nsh/base";
import {appearanceTokens as theme} from "./native-appearance";
import {isWebLink} from "./markdown/references";

export function safeMarketLink(url:string){
 if(!/^https:\/\//i.test(url)||!isWebLink(url)||/%(?![a-f\d]{2})/i.test(url))return false;
 return new URL(url).port!=="0";
}
export function visitMarketLink(url:string){
 if(safeMarketLink(url))void openUrl(url).catch(()=>{});
}
export function marketDocument(source:string){
 const tree=TextView.parse(source,{html:false,math:false,alerts:false});
 return JSON.parse(JSON.stringify(tree,(_,node)=>{
  if(node?.type==="image")return {type:"text",text:node.alt??""};
  if(node?.type==="link"&&!safeMarketLink(node.url))return {type:"text",text:TextView.plainText({blocks:[{type:"paragraph",content:node.content}]})};
  return node;
 })) as typeof tree;
}
export function MarketReadme(p:{source:string}){
 const document=marketDocument(p.source);
 return <TextView document={document} options={{html:false,math:false,alerts:false}} links="report" onLinkPress={event=>visitMarketLink(event.url)}
  styles={{root:{fontSize:14,lineHeight:23,color:theme()["editor-text"]},heading1:{fontSize:20,lineHeight:30,fontWeight:600},heading2:{fontSize:16,lineHeight:26,fontWeight:600},link:{color:theme().accent}}}
  renderImage={image=><Text>{image.alt??""}</Text>}/>;
}
