import {isReeflatId,type Invoke} from '@reeflat/contracts';
import {resourceObject,resourceReader,type ResourceOrder,type SnapshotPage,type ResourceItem} from '../../../sdk/plugin/resource-client.ts';
export type LauncherSource='desktop'|'folder'|'custom';
export interface LauncherRow extends ResourceItem{}
export interface LauncherPage extends SnapshotPage{source:LauncherSource;bound:boolean;displayName:string|null;state?:string|null;items:LauncherRow[];nextCursor:string|null}
export function decodeLauncherPage(value:unknown):LauncherPage{
 if(!resourceObject(value)||!['desktop','folder','custom'].includes(String(value.source))||typeof value.bound!=='boolean'||!Array.isArray(value.items)||value.items.length>20||new TextEncoder().encode(JSON.stringify(value)).length>8192||value.nextCursor!==null&&(typeof value.nextCursor!=='string'||value.nextCursor.length>4096))throw Error('invalid_launcher_page');
 const seen=new Set<string>();for(const row of value.items){if(!resourceObject(row)||typeof row.id!=='string'||!row.id||row.id.length>2048||seen.has(row.id)||typeof row.title!=='string'||!row.title||row.title.length>512||!['file','directory','system','link','application','local'].includes(String(row.kind))||value.source==='custom'&&!isReeflatId(row.id))throw Error('invalid_launcher_item');seen.add(row.id);}
 return value as unknown as LauncherPage;
}
export function createLauncherClient(invoke:Invoke){
 return (source:LauncherSource,order:ResourceOrder,progress:(count:number)=>void)=>resourceReader(invoke,{source,...order},value=>{
  const page=decodeLauncherPage(value);
  if(page.source!==source||page.previousCursor!=null&&typeof page.previousCursor!=="string")throw Error("launcher_source_changed");
  return page;
 },progress);
}
