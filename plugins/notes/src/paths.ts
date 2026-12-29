import {utf8Length} from './markdown.ts';
export type NotePathNode={fileId:string;title:string;parentId:string|null;revision?:number};
export type NoteNameError='empty'|'invalid'|'reserved'|'long'|'duplicate'|'path';
export const titleKey=(value:string)=>value.normalize('NFC').toLowerCase();
const bytes=(value:string)=>utf8Length(value);
export function noteNameError(title:string):NoteNameError|null {
 if(!title.trim())return 'empty';
 if(/[\\/:<>"|?*\u0000-\u001f\u007f]/.test(title)||/[. ]$/.test(title)||title==='.'||title==='..')return 'invalid';
 if(/^(con|prn|aux|nul|conin\$|conout\$|com[0-9¹²³]|lpt[0-9¹²³])(?:\.|$)/i.test(title)||['.local','.reeflat','.nosync','_by-id'].includes(titleKey(title)))return 'reserved';
 try{bytes(title);}catch{return 'invalid';}
 return null;
}
export function validTopicFolder(folder:string){
 if(!folder)return true;
 if(folder.split('/').some(part=>noteNameError(part)))return false;
 return bytes('docs/'+folder)<=512;
}
export function* notePathSteps(nodes:Map<string,NotePathNode>):Generator<void,Map<string,string>> {
 let checked=0;
 const paths=new Map<string,string>(),visiting=new Set<string>(),siblings=new Set<string>();
 for(const node of nodes.values()){
  const error=noteNameError(node.title);if(error)throw Error(error);
  const key=JSON.stringify([node.parentId,titleKey(node.title)]);
  if(siblings.has(key))throw Error('duplicate');siblings.add(key);
  if(++checked%128===0)yield;
 }
 const files=new Set<string>();
 for(const id of nodes.keys()){
  const chain:NotePathNode[]=[];
  for(let cursor:string|null=id;cursor!==null&&!paths.has(cursor);){
   const node=nodes.get(cursor);
   if(!node||visiting.has(cursor))throw Error('path');
   visiting.add(cursor);
   chain.push(node);
   cursor=node.parentId;
   if(++checked%128===0)yield;
  }
  while(chain.length){
   const node=chain.pop()!;
   const prefix=node.parentId===null?'docs':paths.get(node.parentId)!.slice(0,-3);
   const name=node.title+'.md';
   let location=prefix+'/'+name;
   if(bytes(name)>128||bytes(location)>512){
    if(!/^[a-zA-Z0-9-]+$/.test(node.fileId)||bytes(node.fileId+'.md')>128)throw Error('path');
    location='docs/_by-id/'+node.fileId+'.md';
   }
   const key=titleKey(location);
   if(files.has(key))throw Error('duplicate');
   files.add(key);
   paths.set(node.fileId,location);
   visiting.delete(node.fileId);
   if(++checked%128===0)yield;
  }
 }
 for(const node of nodes.values()){
  if(node.parentId!==null&&files.has(titleKey(paths.get(node.parentId)!.slice(0,-3))))throw Error('duplicate');
  if(++checked%128===0)yield;
 }
 return paths;
}
export function notePaths(nodes:Map<string,NotePathNode>):Map<string,string> {
 const steps=notePathSteps(nodes);
 for(;;){const next=steps.next();if(next.done)return next.value;}
}
export function proposedPaths(nodes:Map<string,NotePathNode>,candidate:NotePathNode){return notePaths(new Map([...nodes,[candidate.fileId,candidate]]));}
