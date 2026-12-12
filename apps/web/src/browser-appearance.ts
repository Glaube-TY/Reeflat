import {hostInvoke,type PluginRow} from './native';
import {browserResources,resourceData,type BrowserResource} from './browser-resources';

export async function browserAppearanceResource(row:PluginRow,path:string):Promise<BrowserResource> {
 if(!row.registered||row.issue||!row.appearance?.resources.includes(path))throw Error('appearance_unavailable');
 const reply=await hostInvoke<{mime:string;base64:string}>('platform.plugins.resources.read',{context:row.context,key:row.key,installationId:row.installationId,installationRevision:row.revision,path});
 if(!reply.ok||!reply.result)throw Error(reply.code);
 return {mime:reply.result.mime,bytes:Uint8Array.from(atob(reply.result.base64),char=>char.charCodeAt(0))};
}
export async function browserAppearance(row:PluginRow):Promise<Map<string,BrowserResource>> {
 const resources=new Map<string,BrowserResource>();let total=0;
 if(!row.appearance||row.appearance.resources.length>256)throw Error('appearance_unavailable');
 for(const path of row.appearance.resources){
  const resource=await browserAppearanceResource(row,path);total+=resource.bytes.length;
  if(total>4*1024*1024)throw Error('body_too_large');resources.set(path,resource);
 }
 return resources;
}
export async function browserTheme(row:PluginRow):Promise<string> {
 const resources=await browserAppearance(row),entry=row.appearance!.entry;
 return browserResources(resources).css(new TextDecoder('utf-8',{fatal:true}).decode(resources.get(entry)!.bytes),entry);
}
export async function browserIcons(row:PluginRow):Promise<Record<string,string>> {
 const resources=await browserAppearance(row);
 return Object.fromEntries(Object.entries(row.appearance!.icons).map(([name,path])=>{const resource=resources.get(path);if(!resource||!resource.mime.startsWith('image/'))throw Error('invalid_icon');return [name,resourceData(resource)];}));
}
