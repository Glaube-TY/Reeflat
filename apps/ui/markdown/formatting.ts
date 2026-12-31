import {activeLines,replaceSource,type Change,type Selection} from "./source";
export type InlineFormat="bold"|"italic"|"strike"|"code";
const markers={bold:"**",italic:"*",strike:"~~",code:"`"};
export function toggleFormat(source:string, selection:Selection, format:InlineFormat):Change {
  const from=Math.min(selection.anchor,selection.head),to=Math.max(selection.anchor,selection.head);
  const selected=source.slice(from,to);
  let marker=markers[format];
  if(format==="code"){
    const lengths=selected.match(/`+/g)?.map(run=>run.length)??[];
    marker="`".repeat(1+Math.max(0,...lengths));
  }
  if(source.slice(from-marker.length,from)===marker&&source.slice(to,to+marker.length)===marker)
    return replaceSource(source,from-marker.length,to+marker.length,selected,from-marker.length,to-marker.length);
  if(selected.length>=marker.length*2&&selected.startsWith(marker)&&selected.endsWith(marker))
    return replaceSource(source,from,to,selected.slice(marker.length,-marker.length),from,to-marker.length*2);
  return replaceSource(source,from,to,marker+selected+marker,from+marker.length,to+marker.length);
}

type PrefixEdit={from:number;to:number;insert:string};
function changed(source:string, selection:Selection, edits:PrefixEdit[]):Change|undefined{
  if(!edits.length)return;
  const positions=(position:number)=>{let offset=0;for(const edit of edits){
    if(position<edit.from)break;
    if(position<=edit.to)return edit.from+offset+edit.insert.length;
    offset+=edit.insert.length-(edit.to-edit.from);
  }return position+offset;};
  let next="",cursor=0;
  for(const edit of edits){next+=source.slice(cursor,edit.from)+edit.insert;cursor=edit.to;}
  return {source:next+source.slice(cursor),edits:edits.map(({from,to,insert})=>({from,removed:source.slice(from,to),inserted:insert})),
    selection:{anchor:positions(selection.anchor),head:positions(selection.head)}};
}
function lineParts(text:string){
  const leading=/^[ \t]*(?:>[ \t]*)*/.exec(text)![0];
  const rest=text.slice(leading.length);
  const marker=/^(?:[-+*]|\d+[.)])(?:[ \t]+|$)(?:\[[ xX]\](?:[ \t]+|$))?/.exec(rest)?.[0]??"";
  const heading=/^#{1,6}(?:[ \t]+|$)/.exec(rest.slice(marker.length))?.[0]??"";
  const kind=!marker?"none":/\[[ xX]\]/.test(marker)?"task":/^\d/.test(marker)?"ordered":"bullet";
  return {leading,marker,heading,kind};
}
export function listFormat(source:string,selection:Selection,kind:"bullet"|"ordered"|"task"){
  const selected=activeLines(source,selection),lines=selected.filter(line=>line.text.trim()||selected.length===1);
  const active=lines.every(line=>lineParts(line.text).kind===kind),counts=new Map<string,number>();
  return changed(source,selection,lines.map(line=>{
    const part=lineParts(line.text),from=line.from+part.leading.length;
    const index=(counts.get(part.leading)??0)+1;counts.set(part.leading,index);
    const insert=active?"":kind==="bullet"?"- ":kind==="ordered"?index+". ":part.kind==="task"?part.marker:"- [ ] ";
    return {from,to:from+part.marker.length+part.heading.length,insert};
  }));
}
export function quoteFormat(source:string,selection:Selection){
  const lines=activeLines(source,selection),active=lines.every(line=>lineParts(line.text).leading.includes(">"));
  return changed(source,selection,lines.map(line=>{
    const indent=/^[ \t]*/.exec(line.text)![0].length,mark=/^>[ \t]?/.exec(line.text.slice(indent))?.[0]??"";
    return {from:line.from+indent,to:line.from+indent+(active?mark.length:0),insert:active?"":"> "};
  }));
}
export function indentLines(source:string,selection:Selection,decrease:boolean){
  return changed(source,selection,activeLines(source,selection).map(line=>{
    const indent=/^(?:\t| {1,2})/.exec(line.text)?.[0].length??0;
    return {from:line.from,to:line.from+(decrease?indent:0),insert:decrease?"":"  "};
  }).filter(edit=>edit.from!==edit.to||edit.insert!==""));
}
export function insertBlock(source:string,selection:Selection,value:string,offset=0,length=0){
  const lines=activeLines(source,selection),line=lines.at(-1);
  if(!line)return;
  const filled=!!line.text.trim(),at=filled?line.to:line.from,gap=line.separator.repeat(2),prefix=filled?gap:"";
  const adapt=(body:string)=>body.replace(/\r\n?|\n/g,line.separator);
  const start=at+prefix.length+adapt(value.slice(0,offset)).length;
  return replaceSource(source,at,at,prefix+adapt(value)+gap,start,start+adapt(value.slice(offset,offset+length)).length);
}

export function headingLevel(source:string, selection:Selection, level:number) {
  if(!Number.isInteger(level)||level<0||level>6)return;
  const lines=activeLines(source,selection);
  if(!lines.length)return;
  return changed(source,selection,lines.flatMap(line=>{
    const part=lineParts(line.text),from=line.from+part.leading.length+part.marker.length,to=from+part.heading.length;
    const insert=level?"#".repeat(level)+" ":"";
    const edits:PrefixEdit[]=part.heading===insert?[]:[{from,to,insert}];
    const closing=!level&&part.heading?/[ \t]+#+[ \t]*$/.exec(line.text):null;
    if(closing)edits.push({from:Math.max(to,line.from+closing.index),to:line.to,insert:""});
    return edits;
  }));
}
export function link(source:string, selection:Selection, uri:string, image=false, label="Link text") {
  const from=Math.min(selection.anchor,selection.head),to=Math.max(selection.anchor,selection.head);
  const selected=source.slice(from,to),isUrl=/^https?:\/\/\S+$/.test(selected);
  const caption=(isUrl?label:selected||label).replace(/[\\[\]]/g,"\\$&");
  const prefix=(image?"![":"[")+caption+"](",target=isUrl?selected:uri||"https://";
  return replaceSource(source,from,to,prefix+target+")",from+prefix.length,from+prefix.length+target.length);
}
export function fence(source:string,selection:Selection,language="") {
  const from=Math.min(selection.anchor,selection.head),to=Math.max(selection.anchor,selection.head);
  const body=source.slice(from,to),marker="`".repeat(Math.max(3,1+Math.max(0,...(body.match(/`+/g)??[]).map(run=>run.length))));
  const ending=activeLines(source,selection)[0].separator,before=marker+language+ending;
  return replaceSource(source,from,to,before+body+ending+marker,from+before.length,from+before.length+body.length);
}
