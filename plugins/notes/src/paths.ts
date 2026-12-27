import {utf8Length} from './markdown.ts';
export type NotePathNode={fileId:string;title:string;parentId:string|null;revision?:number};
export type NoteNameError='empty'|'invalid'|'reserved'|'long'|'duplicate'|'path';
export const titleKey=(value:string)=>value.normalize('NFC').toLowerCase();
const bytes=(value:string)=>utf8Length(value);
export function noteNameError(title:string):NoteNameError|null {
 if(!title.trim())return 'empty';
 if(/[\\/:<>"|?*\u0000-\u001f\u007f]/.test(title)||/[. ]$/.test(title)||title==='.'||title==='..')return 'invalid';
 if(/^(con|prn|aux|nul|conin\$|conout\$|com[0-9¹²³]|lpt[0-9¹²³])(?:\.|$)/i.test(title)||['.local','.reeflat','.nosync'].includes(titleKey(title)))return 'reserved';
 try{if(bytes(title+'.md')>128)return 'long';}catch{return 'invalid';}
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
 function visit(id:string):string {
  const known=paths.get(id);if(known)return known;
  const node=nodes.get(id);if(!node||visiting.has(id))throw Error('path');
  visiting.add(id);
  const prefix=node.parentId===null?'docs':visit(node.parentId).slice(0,-3);
  const location=prefix+'/'+node.title+'.md';if(bytes(location)>512)throw Error('path');
  paths.set(id,location);visiting.delete(id);return location;
 }
 const files=new Set<string>();
 for(const id of nodes.keys()){
  files.add(titleKey(visit(id)));
  if(++checked%128===0)yield;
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
