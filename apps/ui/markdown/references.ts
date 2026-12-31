import {validWikiTarget} from "./wikilinks";
export const isRelativeLink=(value:string)=>!!value&&value.length<=2048&&!/^(?:[a-z][a-z0-9+.-]*:|[\\/#])/i.test(value)&&!/[\\\u0000-\u0020\u007f]/.test(value);
export function isWebLink(value:string) {
  if(value.length>2048||!/^https?:\/\/[^/?#@]+(?:[/?#]|$)/i.test(value)||/[\u0000-\u0020\u007f\\]/.test(value))return false;
  try{const parsed=new URL(value);return (parsed.protocol==="https:"||parsed.protocol==="http:")&&!!parsed.hostname&&!parsed.username&&!parsed.password;}catch{return false;}
}
export function wikiSpans(source:string) {
  const matches:{target:string;label:string;from:number;to:number}[]=[];
  let close=-1;
  for(let start=source.indexOf("[[");start>=0;start=source.indexOf("[[",start+1)){
    if(start>0&&"!\\[".includes(source[start-1]))continue;
    if(close<start+2)close=source.indexOf("]]",start+2);
    if(close<0)break;
    if(close-start>4096)continue;
    const body=source.slice(start+2,close); if(/[\r\n]/.test(body))continue;
    let separator=-1;
    for(let i=0;i<body.length;i++){if(body[i]==="\\"){i++;continue;}if(body[i]==="|"){separator=i;break;}}
    const target=(separator<0?body:body.slice(0,separator)).trim();
    if(!validWikiTarget(target))continue;
    const label=separator<0?target.replace(/\.md$/i,"").split("/").at(-1)!:body.slice(separator+1).replace(/\\([\\[\]|])/g,"$1");
    matches.push({target,label:label||target,from:start,to:close+2});start=close+1;
  }
  return matches;
}
export function footnote(source:string,at:number){
  if(at<0||at>source.length)return;
  const used=new Set([...source.matchAll(/\[\^(\d+)\]/g)].map(match=>match[1]));let id=1;
  while(used.has(String(id)))id++;
  const reference="[^"+id+"]", gap=at===source.length?"\n\n":source.endsWith("\n\n")?"":source.endsWith("\n")?"\n":"\n\n";
  const next=source.slice(0,at)+reference+source.slice(at)+gap+reference+": ";
  return {source:next,edits:[{from:at,removed:"",inserted:reference},{from:source.length,removed:"",inserted:gap+reference+": "}],selection:{anchor:next.length,head:next.length}};
}
