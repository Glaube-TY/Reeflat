import {parse} from 'es-module-lexer/minimal/js';

export interface BrowserResource {mime:string;bytes:Uint8Array}
const decoder=new TextDecoder('utf-8',{fatal:true});
const root='https://reeflat.invalid/package/';
export function packagePath(reference:string,from:string):string {
 const url=new URL(reference,new URL(from,root));
 if(url.origin!=='https://reeflat.invalid'||url.search||!url.pathname.startsWith('/package/'))throw Error('resource_unavailable');
 return decodeURIComponent(url.pathname.slice('/package/'.length));
}
export function resourceData(resource:BrowserResource):string {
 let binary='';for(let offset=0;offset<resource.bytes.length;offset+=8192)binary+=String.fromCharCode(...resource.bytes.subarray(offset,offset+8192));
 return 'data:'+resource.mime+';base64,'+btoa(binary);
}
export function browserResources(resources:Map<string,BrowserResource>) {
 const urls=new Map<string,string>(),active=new Set<string>();
 const resolve=(reference:string,from:string):string=>{
  if(reference.startsWith('#'))return reference;
  if(reference.startsWith('data:'))return reference;
  return get(packagePath(reference,from));
 };
 const css=(source:string,from:string):string=>source
  .replace(/@import\s+(["'])([^"']+)\1/g,(_all,_quote,url:string)=>'@import url("'+resolve(url,from)+'")')
  .replace(/url\(\s*(?:"([^"\n]*)"|'([^'\n]*)'|([^\s)]*))\s*\)/g,(_all,a,b,c)=>'url("'+resolve(a??b??c,from)+'")');
 const get=(name:string):string=>{
  const cached=urls.get(name);if(cached)return cached;
  const resource=resources.get(name);if(!resource)throw Error('resource_unavailable');
  if(active.has(name))throw Error('cyclic_resource');active.add(name);
  let next=resource;
  if(resource.mime.startsWith('text/css'))next={mime:resource.mime,bytes:new TextEncoder().encode(css(decoder.decode(resource.bytes),name))};
  const value=resourceData(next);urls.set(name,value);active.delete(name);return value;
 };
 const module=(source:string,from:string)=>{
  const [imports]=parse(source),changes:{start:number;end:number;text:string}[]=[];
  for(const item of imports){
   if(item.d===-2){changes.push({start:item.s,end:item.e,text:'({url:'+JSON.stringify(new URL(from,root).href)+'})'});continue;}
   if(item.n===undefined)throw Error('dynamic_import_requires_literal');
   const name=packagePath(item.n,from);if(!resources.has(name))throw Error('resource_unavailable');
   const text=new URL(name,root).href;
   changes.push({start:item.s,end:item.e,text:item.d>=0?JSON.stringify(text):text});
  }
  for(const item of changes.sort((a,b)=>b.start-a.start))source=source.slice(0,item.start)+item.text+source.slice(item.end);
  return source;
 };
 const imports:Record<string,string>={};
 for(const [name,resource]of resources)if(/^(text|application)\/javascript/.test(resource.mime)){
  const url=resourceData({mime:'text/javascript',bytes:new TextEncoder().encode(module(decoder.decode(resource.bytes),name))});urls.set(name,url);imports[new URL(name,root).href]=url;
 }
 for(const name of resources.keys())get(name);
 return {get,resolve,css,module,imports,urls:Object.fromEntries([...urls].map(([name,url])=>[new URL(name,root).href,url]))};
}
