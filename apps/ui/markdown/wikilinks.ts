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
