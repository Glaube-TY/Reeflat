import {validWikiTarget,wikiMarkdown} from "./wikilinks";
import {replaceSource} from "./source";

export function wikiQuery(source:string, cursor:number) {
  if(cursor<0||cursor>source.length)return;
  const start=Math.max(0,cursor-4096), match=/(?:^|[^!\\\[])\[\[([^\[\]|\r\n]*)$/.exec(source.slice(start,cursor));
  if(!match)return;
  return {from:cursor-match[1].length-2,to:cursor,query:match[1]};
}
export function chooseWiki(source:string, cursor:number, target:string,label?:string) {
  const query=wikiQuery(source,cursor);if(!query||!validWikiTarget(target))return;
  const end=source.slice(cursor,cursor+2)==="]]"?cursor+2:cursor;
  return replaceSource(source,query.from,end,wikiMarkdown(target,label));
}
