import type {TextStyle} from "nsh";
import type {EditorBlock,EditorDecoration,EditorRange} from "nsh/base";
import type {BlockDirectory,BlockSpan} from "./structure";
import type {DocumentText} from "./session";
import {replaceSource} from "./source";
import {imageSpans} from "./image-format";
import {isRelativeLink,isWebLink,wikiSpans} from "./references";

type Hit={from:number;to:number;task?:number;link?:string;wiki?:boolean};
type Palette={accent:string;muted:string;stone:string;fontSize:number;lineHeight:number};

export function toggleTask(source:string,at:number){
  if(!/^\[[ xX]\]$/.test(source.slice(at-1,at+2)))return;
  const body=/[ \t]/.test(source.charAt(at+2))?at+3:at+2;
  return replaceSource(source,at,at+1,source[at]===" "?"x":" ",body);
}

function linkDestination(value:string){
  const match=/^\s*(?:<([^<>]+)>|([^\s<>]+))(?:\s+(?:"(?:[^"\\]|\\.)*"|'(?:[^'\\]|\\.)*'|\([^()]*\)))?\s*$/.exec(value);
  return (match?.[1]??match?.[2])?.replace(/\\([()])/g,"$1");
}

function thumbnailHeight(source:string){
  const image=imageSpans(source)[0];
  if(!image?.height)return 150;
  return Math.min(150,image.width?Math.ceil(240*image.height/image.width):image.height);
}

export function livePreview(document:DocumentText,catalog:BlockDirectory,visible:EditorRange,active:[number,number,number?],palette:Palette,definitions?:ReadonlyMap<string,string>){
  const decorations:EditorDecoration[]=[],blocks:EditorBlock[]=[],hits:Hit[]=[];
  const previews=new Map<string,BlockSpan>();
  const {value,lines}=document;
  let budget=32768;
  const first=Math.max(0,visible.start.line-4),last=Math.min(lines.length-1,visible.end.line+4);
  for(let line=first;line<=last&&budget>0;line++){
    const start=lines[line],end=(lines[line+1]??value.length+1)-1;
    const left=line===visible.start.line?Math.max(0,visible.start.column-1024):0;
    const offset=start+left;
    const part=value.slice(offset,Math.min(end,offset+Math.min(16384,budget)));
    budget-=part.length;
    if(!part)continue;
    const row=catalog.block(document.original(offset));
    const editing=active[0]<=line&&active[1]>=line;
    function mark(from:number,to:number,attributes:Omit<EditorDecoration,"range"|"style"|"labelStyle">&{style?:TextStyle;labelStyle?:TextStyle}){
      if(to>from)decorations.push({range:{start:{line,column:left+from},end:{line,column:left+to}},...attributes});
    }
    function hide(from:number,to:number,label=""){
      mark(from,to,editing?{style:{color:palette.muted}}:{label,labelStyle:{color:palette.accent}});
    }
    if(row?.kind==="codeBlock"){
      mark(0,part.length,{fontFamily:"monospace",style:{backgroundColor:palette.stone}});
      continue;
    }
    const table=row?.kind==="table"&&row.source.length<=16384;
    if(table&&document.position(row.from).line<line){
      if(!editing)hide(0,part.length);
      continue;
    }
    if(!left&&row&&document.position(row.from).line===line&&row.source.length<=16384){
      if(table||/^\s*(?:!\[|<img\s)/i.test(part)){
        const id=String(row.id);
        const rows=table?row.source.split("\n").length-1:0;
        const height=table?Math.min(440,20+rows*(palette.lineHeight+7)):thumbnailHeight(part)+28;
        blocks.push({id,line:line+Math.floor(rows/2),height,placement:table?"below":"above"});
        previews.set(id,row);
        if(!editing)hide(0,part.length);
        continue;
      }
    }
    const heading=!left&&/^( {0,3})(#{1,6})\s+/.exec(part);
    if(heading){
      hide(0,heading[0].length);
      mark(heading[0].length,part.length,{fontWeight:"bold",fontSize:palette.fontSize*(1.9-heading[2].length*.14)});
    }
    const task=!left&&/^\s*(?:[-*+]|\d+[.)])\s+\[([ xX])\](?=\s|$)/.exec(part);
    if(task){
      const to=task[0].length;
      if(editing&&(line!==active[0]||(active[2]??0)<to))hide(0,to);
      else mark(0,to,{label:task[1]===" "?"☐":"☑",labelStyle:{color:palette.accent}});
      hits.push({from:offset,to:offset+to,task:document.original(offset+to-2)});
    }
    const inline=/\x60[^\x60]+\x60|\[\[[^\]]{1,4096}\]\]|(?<!!)\[[^\]]{1,1024}\](?:\((?:[^()"\\]|\\.|"(?:[^"\\]|\\.)*"|\([^()]*\))*\)|\[[^\]]*\])|(\*\*|~~|\*|_)(?=\S)(.+?)\1/g;
    for(const match of part.matchAll(inline)){
      const token=match[0],from=match.index,to=from+token.length;
      if(from&&part[from-1]==="\\")continue;
      if(token.startsWith("[")){
        const wiki=wikiSpans(token)[0],close=token.indexOf("]");
        const reference=token.slice(close+2,-1);
        const target=token[close+1]==="("?reference:catalog.references("["+(reference||token.slice(1,close))+"]",definitions).replace(/^ {0,3}\[[^\]\n]+\]:/,"");
        const url=wiki?.target??linkDestination(target);
        if(!url||!wiki&&!isWebLink(url)&&!isRelativeLink(url)&&!url.startsWith("#"))continue;
        if(wiki&&!editing)hide(from,to,wiki.label);
        else{
          if(!wiki){hide(from,from+1);hide(from+close,to);}
          mark(from+(wiki?0:1),wiki?to:from+close,{style:{color:palette.accent}});
        }
        hits.push({from:offset+from,to:offset+to,link:url,wiki:!!wiki});
      }else{
        const delimiter=match[1],length=delimiter?.length??1;
        hide(from,from+length);hide(to-length,to);
        mark(from+length,to-length,!delimiter?{fontFamily:"monospace",style:{backgroundColor:palette.stone}}:
          delimiter==="**"?{fontWeight:"bold"}:delimiter==="~~"?{style:{textDecorationLine:"line-through"}}:{style:{fontStyle:"italic"}});
      }
    }
  }
  return {decorations,blocks,previews,hits};
}
