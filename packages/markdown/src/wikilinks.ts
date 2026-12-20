import type MarkdownIt from 'markdown-it';
export interface WikiSpan {target:string;from:number;to:number}
const nameKey=(value:string)=>value.normalize('NFC').toLowerCase();
const withoutExtension=(value:string)=>value.replace(/\.md$/i,'');
export const validWikiTarget=(value:string)=>!!value&&value.length<=2048&&value===value.trim()&&!/[\\[\]|#^:<>\u0000-\u001f\u007f]/.test(value)&&!value.startsWith('/')&&value.split('/').every(part=>part!==''&&part!=='.'&&part!=='..');
export function resolveWiki(from:string,target:string,paths:ReadonlyMap<string,string>):string|null{
 if(!validWikiTarget(target))return null;const wanted=nameKey(withoutExtension(target)),exact=[...paths].find(([,path])=>nameKey(withoutExtension(path))===wanted);if(exact)return exact[0];const items=[...paths].filter(([,path])=>{const key=nameKey(withoutExtension(path));return key===wanted||key.endsWith('/'+wanted);});
 if(items.length===1)return items[0][0];if(!target.includes('/')){const folder=nameKey(from.slice(0,from.lastIndexOf('/')+1)),near=items.filter(([,path])=>nameKey(path.slice(0,path.lastIndexOf('/')+1))===folder);if(near.length===1)return near[0][0];}return null;
}
export function wikiTarget(id:string,paths:ReadonlyMap<string,string>,qualified=false):string{
 const path=withoutExtension(paths.get(id)??''),name=path.split('/').at(-1)??'';
 const target=!qualified&&[...paths.values()].filter(value=>nameKey(withoutExtension(value).split('/').at(-1)??'')===nameKey(name)).length===1?name:path;return /\.md$/i.test(name)?target+'.md':target;
}
export function rewrittenWikiTarget(sourceId:string,target:string,paths:ReadonlyMap<string,string>,before?:ReadonlyMap<string,string>):string|null{
 const from=paths.get(sourceId);if(!from)return null;const previous=before?.get(sourceId),oldId=previous&&before?resolveWiki(previous,target,before):null,currentId=resolveWiki(from,target,paths),id=oldId??currentId;if(!id||!paths.has(id))return null;
 const oldPath=oldId?before?.get(id):undefined,newPath=paths.get(id)!,renamed=oldPath!==undefined&&oldPath!==newPath&&(target.includes('/')||oldPath.split('/').at(-1)!==newPath.split('/').at(-1));
 if(currentId===id&&!renamed)return null;let next=wikiTarget(id,paths,target.includes('/'));if(/\.md$/i.test(target)&&!/\.md$/i.test(next))next+='.md';return validWikiTarget(next)&&next!==target?next:null;
}
export function wikiMarkdown(target:string,label?:string):string{return '[['+target+(label===undefined?'':'|'+label.replace(/[\\[\]|]/g,'\\$&').replace(/[\r\n]/g,' '))+']]';}
function wikiSeparator(value:string){for(let i=0;i<value.length;i++){if(value[i]==='\\'){i++;continue;}if(value[i]==='|')return i;}return -1;}
export function wikilinks(parser:InstanceType<typeof MarkdownIt>){
 parser.inline.ruler.before('link','rf-wikilink',(state,silent)=>{
  const from=state.pos;if(silent||state.linkLevel>0||state.src.slice(from,from+2)!=='[['||from>0&&['!','[','\\'].includes(state.src[from-1]))return false;
  const relativeEnd=state.src.slice(from+2,Math.min(state.posMax,from+4096)).indexOf(']]');if(relativeEnd<0)return false;const end=from+2+relativeEnd,body=state.src.slice(from+2,end),separator=wikiSeparator(body),target=(separator<0?body:body.slice(0,separator)).trim();
  if(!validWikiTarget(target)||/\r|\n/.test(body)||/[\[\]]/.test(separator<0?'':body.slice(separator+1).replace(/\\[\[\]]/g,'')))return false;
  const token=state.push('rf_wikilink','a',0),label=separator<0?withoutExtension(target).split('/').at(-1)!:body.slice(separator+1).replace(/\\([\\[\]|])/g,'$1');token.content=label||target;token.meta={wiki:{target,from:from+2+body.indexOf(target),to:from+2+body.indexOf(target)+target.length}};
  state.pos=end+2;return true;
 });
 parser.renderer.rules.rf_wikilink=(tokens,index)=>{const token=tokens[index],target=(token.meta!.wiki as WikiSpan).target;return '<a class="rf-markdown-link" href="'+parser.utils.escapeHtml(target.split('/').map(encodeURIComponent).join('/'))+'" data-rf-wikilink="'+parser.utils.escapeHtml(target)+'">'+parser.utils.escapeHtml(token.content)+'</a>';};
}
