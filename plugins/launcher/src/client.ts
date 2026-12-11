import {isReeflatId,type Invoke} from '@reeflat/contracts';
import {resourceObject,resourceRead,type ResourceItem} from '../../../packages/ui/src/resource-react';
export type LauncherSource='desktop'|'folder'|'custom';
export interface LauncherRow extends ResourceItem{}
export interface LauncherPage{source:LauncherSource;bound:boolean;displayName:string|null;state?:string|null;items:LauncherRow[];nextCursor:string|null}
export function decodeLauncherPage(value:unknown):LauncherPage{
 if(!resourceObject(value)||!['desktop','folder','custom'].includes(String(value.source))||typeof value.bound!=='boolean'||!Array.isArray(value.items)||value.items.length>20||new TextEncoder().encode(JSON.stringify(value)).length>8192||value.nextCursor!==null&&(typeof value.nextCursor!=='string'||value.nextCursor.length>4096))throw Error('invalid_launcher_page');
 const seen=new Set<string>();for(const row of value.items){if(!resourceObject(row)||typeof row.id!=='string'||!row.id||row.id.length>2048||seen.has(row.id)||typeof row.title!=='string'||!row.title||row.title.length>512||!['file','directory','system','link','application','local'].includes(String(row.kind))||value.source==='custom'&&!isReeflatId(row.id))throw Error('invalid_launcher_item');seen.add(row.id);}
 return value as unknown as LauncherPage;
}
export function createLauncherClient(invoke:Invoke){return {async all(source:LauncherSource,signal?:AbortSignal):Promise<LauncherPage>{
 const items:LauncherRow[]=[],ids=new Set<string>(),cursors=new Set<string>();let cursor:string|undefined,first:LauncherPage|undefined;
 for(;;){
  const page=decodeLauncherPage(await resourceRead(invoke,'browse',{source,...(cursor?{cursor}:{})},signal));
  if(page.source!==source||first&&(page.bound!==first.bound||page.state!==first.state))throw Error('launcher_source_changed');
  first??=page;for(const item of page.items){if(!ids.has(item.id)){ids.add(item.id);items.push(item);}}
  if(page.nextCursor===null)return {...page,items,nextCursor:null};
  if(!page.nextCursor||cursors.has(page.nextCursor))throw Error('invalid_launcher_cursor');
  cursors.add(page.nextCursor);cursor=page.nextCursor;
 }
}};}
