import {resourceRead} from '../../../packages/ui/src/resource-react';
import type {Invoke} from '@reeflat/contracts';
export interface FilesRow {id:string;title:string;kind:'file'|'directory';size?:number;icon?:{pngBase64:string}}
export interface FilesPage {bound:boolean;displayName:string|null;parent:string|null;items:FilesRow[];nextCursor:string|null;state?:string|null;hideWindowsShortcutFiles?:boolean}
const invalid=()=>{throw Error('invalid_files_page');};
const record=(value:unknown):Record<string,unknown>=>value!==null&&typeof value==='object'&&!Array.isArray(value)?value as Record<string,unknown>:invalid();
const text=(value:unknown,max:number):value is string=>typeof value==='string'&&value.length>0&&value.length<=max&&!/[\u0000-\u001f\u007f]/u.test(value);
function entryKey(value:unknown):value is string {
 return text(value,1024)&&!/[\\:\u0000<>"|?*]/u.test(value)&&value.split('/').every(part=>part!==''&&part!=='.'&&part!=='..'&&part.trim()===part&&!part.endsWith('.')&&part.length<=255&&!/^(CON|PRN|AUX|NUL|COM[0-9]|LPT[0-9])(?:\.|$)/i.test(part));
}
const cursor=(value:unknown):value is string=>typeof value==='string'&&/^(0|[1-9][0-9]*)$/.test(value)&&Number.isSafeInteger(Number(value))&&Number(value)<=4096;
export function decodeFilesPage(value:unknown,after?:string):FilesPage {
 const page=record(value);
 if(typeof page.bound!=='boolean'||!Array.isArray(page.items)||page.items.length>20||new TextEncoder().encode(JSON.stringify(value)).length>8192||page.nextCursor!==null&&!cursor(page.nextCursor))return invalid();
 if(!page.bound){if(page.displayName!==null||page.parent!==null||page.items.length||page.nextCursor!==null)return invalid();return {bound:false,displayName:null,parent:null,items:[],nextCursor:null};}
 if(!text(page.displayName,512)||page.parent!==null&&!entryKey(page.parent))return invalid();
 if(page.nextCursor!==null&&(!page.items.length||Number(page.nextCursor)<=Number(after??0)))return invalid();
 const seen=new Set<string>();
 const items=page.items.map(value=>{
  const row=record(value);
  if(!entryKey(row.id)||!text(row.title,255)||row.title!==row.id.split('/').at(-1)||row.id.split('/').slice(0,-1).join('/')!==(page.parent??'')||seen.has(row.id)||row.kind!=='file'&&row.kind!=='directory')return invalid();
  seen.add(row.id);
  const result:FilesRow={id:row.id,title:row.title,kind:row.kind};
  if(row.size!==undefined){if(row.kind!=='file'||!Number.isSafeInteger(row.size)||Number(row.size)<0)return invalid();result.size=Number(row.size);}
  if(row.icon!==undefined){const icon=record(row.icon);if(typeof icon.pngBase64!=='string'||icon.pngBase64.length>5464||!/^iVBORw0KGgo[A-Za-z0-9+/]*={0,2}$/.test(icon.pngBase64)||icon.pngBase64.length%4!==0)return invalid();result.icon={pngBase64:icon.pngBase64};}
  return result;
 });
 if(typeof page.state!=='string'||typeof page.hideWindowsShortcutFiles!=='boolean')return invalid();
 return {bound:true,displayName:page.displayName,parent:page.parent as string|null,items,nextCursor:page.nextCursor as string|null,state:page.state,hideWindowsShortcutFiles:page.hideWindowsShortcutFiles};
}
export function createFilesClient(invoke:Invoke){return {async all(parent='',signal?:AbortSignal):Promise<FilesPage>{
 const items:FilesRow[]=[],ids=new Set<string>();let after:string|undefined,first:FilesPage|undefined;
 for(;;){
  const page=decodeFilesPage(await resourceRead(invoke,'browse',{parent,...(after?{cursor:after}:{})},signal),after);
  if(page.bound&&page.parent!==(parent||null)||first&&(page.bound!==first.bound||page.state!==first.state||page.hideWindowsShortcutFiles!==first.hideWindowsShortcutFiles||page.displayName!==first.displayName))throw Error('files_directory_changed');
  first??=page;for(const item of page.items){if(!ids.has(item.id)){ids.add(item.id);items.push(item);}}
  if(items.length>4096)throw Error('files_directory_limit');
  if(page.nextCursor===null)return {...page,items,nextCursor:null};
  after=page.nextCursor;
 }
}};}
