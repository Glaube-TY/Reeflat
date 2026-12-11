import {mergeText,mergeFields,sameValue} from '../../../sdk/plugin/sync.js';
import {editNote,formatTimestamp,timestamp,type Note} from './markdown.ts';

/** Rebase an editor's changes onto a pinned canonical note, keeping unrelated fields and bytes. */
export interface NoteMergeResolution {body:string;fields:Readonly<Record<string,'local'|'remote'>>}
export function mergeNote(base:Note,local:Note,remote:Note,resolution?:NoteMergeResolution):Note|null {
 if(base.fields.id!==local.fields.id||base.fields.id!==remote.fields.id)return null;
 if(!resolution){
  if(local.source===remote.source||remote.source===base.source)return local;
  if(local.source===base.source)return remote;
 }
 if(resolution&&Object.keys(resolution.fields).some(key=>!['title','tags','parentId','icon'].includes(key)))return null;
 const same=sameValue,changes:Record<string,Note['fields'][string]>={},own:Record<string,Note['fields'][string]>={};
 const {updated:_base,...baseFields}=base.fields,{updated:_local,...localFields}=local.fields,{updated:_remote,...remoteFields}=remote.fields;
 const fields=mergeFields(baseFields,localFields,remoteFields,resolution?.fields);if(!fields)return null;
 for(const key of new Set([...Object.keys(base.fields),...Object.keys(local.fields)])){
  if(key==='updated'||same(base.fields[key],local.fields[key]))continue;
  if(!['title','tags','parentId','icon'].includes(key))return null;
  own[key]=local.fields[key];
  if(!same(fields[key],remote.fields[key]))changes[key]=fields[key];
 }
 // Raw header edits need explicit reconciliation; editor metadata changes use the same serializer.
 if(editNote(base,own,local.body,String(local.fields.updated)).source!==local.source)return null;
 const body=resolution?resolution.body:mergeText(base.body,local.body,remote.body);if(body===null)return null;
 if(resolution&&body===remote.body&&!Object.keys(changes).length)return remote;
 const updated=timestamp(String(local.fields.updated))>timestamp(String(remote.fields.updated))?String(local.fields.updated):String(remote.fields.updated);
 return editNote(remote,changes,body,formatTimestamp(updated));
}
