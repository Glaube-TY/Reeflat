import {translate} from '../../../packages/i18n/messages.mts';
import {useEffect,useLayoutEffect,useRef,useState} from 'react';
import {browserResources,type BrowserResource} from './browser-resources';
import {hostInvoke,isolateExtension,type PluginRow,type Reply,type NativeView} from './native';
import {trackExtensionLoad} from './extension-loading';
import {browserPresentation,emptyBrowserPresentation,onBrowserPresentation,openBrowserConflictDialog} from './browser-host';
import {notify} from '../../../sdk/plugin/ui.js';
import {mobileHost,openMobileLink,renderMobileDocument,releaseMobileDocument} from './mobile';
import {useContextMenu} from '../../../sdk/plugin/menu-react';
import type {ViewConflictPrompt} from './SyncConflicts';
import {renderTauriView,tauriCall,tauriHost} from './tauri-host';

const encode=new TextEncoder();
const viewFrameBudget=tauriHost?12*1024:16384;
const viewRequestBudget=tauriHost?viewFrameBudget:16000;
const bounded=(value:unknown,maximum:number):value is string=>typeof value==='string'&&encode.encode(value).length<=maximum;
const object=(value:unknown):value is Record<string,unknown>=>!!value&&typeof value==='object'&&!Array.isArray(value);
async function resource(surfaceId:string,path:string,signal:AbortSignal):Promise<BrowserResource>{
 let offset=0,mime='',chunks:Uint8Array[]=[],total=-1;
 for(let frame=0;frame<65;frame++){
  signal.throwIfAborted();
  const reply=await hostInvoke<{mime:string;offset:number;totalBytes:number;nextOffset:number|null;contentBase64:string}>('platform.views.resource',{surfaceId,path,offset});
  if(!reply.ok||!reply.result)throw Error(reply.code);
  const value=reply.result,body=Uint8Array.from(atob(value.contentBase64),char=>char.charCodeAt(0));
  if(value.offset!==offset||body.length>65536||!Number.isSafeInteger(value.totalBytes)||value.totalBytes<0||value.totalBytes>4*1024*1024||total>=0&&total!==value.totalBytes||mime&&mime!==value.mime)throw Error('invalid_resource');
  total=value.totalBytes;mime=value.mime;chunks.push(body);offset+=body.length;
  if(value.nextOffset===null){if(offset!==total)throw Error('invalid_resource');const bytes=new Uint8Array(total);let at=0;for(const chunk of chunks){bytes.set(chunk,at);at+=chunk.length;}return {mime,bytes};}
  if(!body.length||value.nextOffset!==offset)throw Error('invalid_resource');
 }
 throw Error('body_too_large');
}
async function documentFor(view:NativeView,signal:AbortSignal){
 if(!view.entry||!view.resources?.includes(view.entry)||view.resources.length>128)throw Error('invalid_view');
 const resources=new Map<string,BrowserResource>();let total=0;
 for(const path of view.resources){const value=await resource(view.surfaceId,path,signal);total+=value.bytes.length;if(total>4*1024*1024)throw Error('body_too_large');resources.set(path,value);}
 const assets=browserResources(resources),document=new DOMParser().parseFromString(new TextDecoder('utf-8',{fatal:true}).decode(resources.get(view.entry)!.bytes),'text/html');
 for(const element of document.querySelectorAll('base,meta[http-equiv],iframe,object,embed'))element.remove();
 for(const element of document.querySelectorAll<HTMLElement>('*')){
  for(const attribute of ['src','href','poster'])if(element.hasAttribute(attribute)){
   const value=element.getAttribute(attribute)!;
   if(element.tagName==='A'){element.removeAttribute(attribute);continue;}
   element.setAttribute(attribute,assets.resolve(value,view.entry));
  }
  if(element.hasAttribute('srcset'))element.removeAttribute('srcset');
  if(element.hasAttribute('style'))element.setAttribute('style',assets.css(element.getAttribute('style')!,view.entry));
 }
 for(const style of document.querySelectorAll('style'))style.textContent=assets.css(style.textContent??'',view.entry);
 for(const script of document.querySelectorAll('script'))if(!script.src&&script.type!=='importmap')script.textContent=assets.module(script.textContent??'',view.entry);
 for(const script of document.querySelectorAll('script[type=importmap]'))script.remove();
 const csp=document.createElement('meta');csp.httpEquiv='Content-Security-Policy';csp.content="default-src 'none'; script-src data: 'unsafe-inline'; style-src data: 'unsafe-inline'; img-src data:; font-src data:; connect-src 'none'; base-uri 'none'; form-action 'none'; frame-src 'none'; object-src 'none'; worker-src 'none'";
 const imports=document.createElement('script');imports.type='importmap';imports.textContent=JSON.stringify({imports:assets.imports}).replaceAll('<','\\u003c');
 const bootstrap=document.createElement('script');
 bootstrap.textContent=`(()=>{
  let port,initialState;
  const listeners=new Set(),queue=[];
  const emit=text=>{
   if(!listeners.size||${mobileHost}){
    const message=JSON.parse(text);
    if(message.type==='view.state'){
     const scheme=message.result.theme['--rf-color-scheme'];
     if(${mobileHost}&&(scheme==='light'||scheme==='dark')){
      const root=document.documentElement;
      root.dataset.rfMode=scheme;
      root.style.setProperty('--rf-color-scheme',scheme);
      root.style.colorScheme=scheme;
     }
     if(!listeners.size)initialState=text;
    }
   }
   for(const handler of listeners)handler(text);
  };
  globalThis.reeflatView=Object.freeze({
   send(text){
    if(typeof text!=='string'||new TextEncoder().encode(text).length>${viewRequestBudget})return 'payload_too_large';
    if(port)port.postMessage(text);else if(queue.length<8)queue.push(text);else return 'limit_exceeded';
   },
   subscribe(handler){
    listeners.add(handler);
    // The host can connect before the View's module has subscribed.
    if(initialState!==undefined){
     const state=initialState;initialState=undefined;
     queueMicrotask(()=>{if(listeners.has(handler))handler(state);});
    }
    return()=>listeners.delete(handler);
   }
  });
  const reportFailure=()=>globalThis.reeflatView.send('reeflat-runtime-failed');
  addEventListener('load',()=>globalThis.reeflatView.send('reeflat-mounted'),{once:true});
  addEventListener('error',reportFailure);
  addEventListener('unhandledrejection',reportFailure);
  addEventListener('message',event=>{
   if(event.source!==parent||event.data!=='reeflat-connect'||port||!event.ports[0])return;
   port=event.ports[0];port.onmessage=event=>emit(event.data);
   for(const text of queue)port.postMessage(text);queue.length=0;
  });
  const BaseURL=URL,map=${JSON.stringify(assets.urls).replaceAll('<','\\u003c')};
  globalThis.URL=class extends BaseURL{constructor(input,base){super(input,base);if(map[this.href])return new BaseURL(map[this.href]);}};
  parent.postMessage('reeflat-ready','*');
 })()`;
 document.head.prepend(csp,imports,bootstrap);
 return '<!doctype html>'+document.documentElement.outerHTML;
}

export function BrowserPluginView({row,view,locale,visible,size,options,onCardFailure}:{size?:'S'|'W';options?:Readonly<Record<string,string>>;onCardFailure:()=>void;row:PluginRow;view:NativeView;locale:'zh'|'en';visible:boolean}){
 const card=view.mount==='mobileBento';
 const layout=useRef({size,options});
 const frame=useRef<HTMLIFrameElement>(null),[document,setDocument]=useState(''),[failed,setFailed]=useState(false),menu=useContextMenu(),latest=useRef(view),localeRef=useRef(locale),menuRef=useRef(menu);latest.current=view;localeRef.current=locale;menuRef.current=menu;
 const complete=useRef<(()=>void)|undefined>(undefined);
 const publishState=useRef<(()=>void)|null>(null),updatePresentation=useRef<(()=>void)|null>(null),showing=useRef(visible);
 useLayoutEffect(()=>{layout.current={size,options};showing.current=visible;if(visible)updatePresentation.current?.();},[visible,size,options]);
 useEffect(()=>{
  const controller=new AbortController();
  setFailed(false);setDocument('');
  complete.current=trackExtensionLoad(()=>{controller.abort();setFailed(true);if(!card)isolateExtension(row,'extension_timeout');});
  void documentFor(view,controller.signal).then(value=>{if(!controller.signal.aborted)setDocument(value);}).catch(()=>{if(!controller.signal.aborted)setFailed(true);});
  return()=>{complete.current?.();controller.abort();};
 },[view.surfaceId,view.generation]);
 useEffect(()=>{if(failed){complete.current?.();if(card)onCardFailure();else isolateExtension(row,'load_failed');}},[failed]);
 useLayoutEffect(()=>{
  const conflictLifetime=new AbortController();let conflictPending=false;
  let port:MessagePort|undefined,sequence=0,pending=0,closed=false,menuPending=false;let menuTimer:ReturnType<typeof setTimeout>|undefined;const notices=new Map<string,ReturnType<typeof notify>>(),iconResources=new Map<string,{mime:string;bytes:Uint8Array}>();let iconSelection='',iconBytes=0;
  const send=(value:unknown)=>{const text=JSON.stringify(value);if(!closed&&bounded(text,viewFrameBudget))port?.postMessage(text);};
  let appearance=showing.current?browserPresentation():emptyBrowserPresentation;
  const state=()=>{const {entry:_entry,resources:_resources,clientCapabilities:_capabilities,...description}=latest.current;return {...description,...(card?layout.current:{}),visible:showing.current,language:localeRef.current,theme:appearance.theme,icons:appearance.icons,iconTransport:'bridge',state:'active'};};
  const publish=()=>send({type:'view.state',result:state()});
  const refreshAppearance=()=>{
   const next=browserPresentation();
   if(showing.current&&next!==appearance){appearance=next;publish();}
  };
  publishState.current=publish;updatePresentation.current=refreshAppearance;
  const receive=async(text:unknown)=>{
   if(!bounded(text,viewRequestBudget)||closed)return;
   let input:Record<string,unknown>;try{input=JSON.parse(text);if(!object(input)||JSON.stringify(input)!==text||Object.keys(input).some(key=>!['requestId','operation','arguments'].includes(key))||input.requestId!==String(sequence+1))return;}catch{return;}
   sequence++;const requestId=input.requestId,writing=input.operation==='api.invoke'||input.operation==='view.menu';
   if(pending>=8){send({requestId,error:'limit_exceeded'});return;}pending++;
   try{
    const surfaceId=view.surfaceId,args=input.arguments;let reply:Reply|undefined;
    if(card&&['view.menu','view.notification','view.conflicts'].includes(String(input.operation))&&(!showing.current||window.document.activeElement!==frame.current||!navigator.userActivation.isActive))reply={ok:false,code:'view_unavailable'};
    else if(input.operation==='view.describe'&&args===undefined)reply={ok:true,result:state()};
    else if(input.operation==='api.discover'&&args===undefined)reply=await hostInvoke('platform.views.discover',{surfaceId});
    else if(input.operation==='api.invoke'&&object(args)&&Object.keys(args).length===2&&typeof args.operationId==='string'&&Object.hasOwn(args,'input'))reply=await window.reeflat!.invoke('platform.views.invoke',{surfaceId,operationId:args.operationId,input:args.input});
    else if(input.operation==='view.conflicts'&&object(args)){
     if(conflictPending)reply={ok:false,code:'limit_exceeded'};
     else if(!showing.current||!frame.current)reply={ok:false,code:'view_unavailable'};
     else{
      conflictPending=true;
      try{
       const context=browserPresentation().context;
       const recordTarget=Object.keys(args).length===2&&typeof args.typeKey==='string'&&typeof args.entityId==='string';
       const checked=recordTarget?{ok:true as const,result:{items:[]}}:await hostInvoke<{items:ViewConflictPrompt['items']}>('platform.sync.conflicts.list',{context,surfaceId,target:args});
       if(closed||!showing.current)throw Error('view_unavailable');
       if(!checked.ok||!checked.result)reply=checked;
       else reply={ok:true,result:await openBrowserConflictDialog({context,surfaceId,moduleKey:view.moduleKey,language:localeRef.current,target:args,items:checked.result.items},conflictLifetime.signal)};
      }finally{conflictPending=false;}
     }
    }
    else if(input.operation==='view.icon'&&object(args)&&Object.keys(args).length===2&&typeof args.name==='string'&&/^[a-z][a-z0-9]*([._-][a-z0-9]+)*$/.test(args.name)&&args.name.length<=64&&Number.isSafeInteger(args.offset)&&Number(args.offset)>=0&&Number(args.offset)<=1048576){
     const pack=appearance.icons,key=JSON.stringify([appearance.context,pack]);if(!pack)throw Error('icons_unavailable');if(iconSelection!==key){iconResources.clear();iconBytes=0;iconSelection=key;}
     let resource=iconResources.get(args.name);
     if(!resource){const reply=await hostInvoke<{mime:string;base64:string}>('platform.plugins.resources.read',{context:appearance.context,key:pack.key,installationId:pack.installationId,installationRevision:pack.revision,icon:args.name});if(!reply.ok||!reply.result||!['image/svg+xml','image/png','image/jpeg','image/webp'].includes(reply.result.mime)||reply.result.base64.length>1398104||JSON.stringify([appearance.context,appearance.icons])!==key)throw Error('icons_unavailable');const bytes=Uint8Array.from(atob(reply.result.base64),char=>char.charCodeAt(0));if(bytes.length>1048576||iconBytes+bytes.length>4*1024*1024||iconResources.size>=256)throw Error('body_too_large');resource={mime:reply.result.mime,bytes};iconBytes+=bytes.length;iconResources.set(args.name,resource);}
     const offset=Number(args.offset);if(offset>resource.bytes.length)throw Error('invalid_argument');const chunk=resource.bytes.slice(offset,offset+8192),next=offset+chunk.length;reply={ok:true,result:{mime:resource.mime,base64:btoa(String.fromCharCode(...chunk)),offset,totalBytes:resource.bytes.length,nextOffset:next===resource.bytes.length?null:next}};
    }else if(input.operation==='view.notification'&&tauriHost&&object(args)){
     const {action,key,message,tone,duration}=args;
     reply=await tauriCall('notifications.view',{action,key,message,tone,duration,surfaceId,generation:view.generation});
    }else if(input.operation==='view.notification'&&object(args)&&typeof args.key==='string'&&args.key.length<=128){
     if(args.action==='close'){notices.get(args.key)?.close();notices.delete(args.key);}
     else if((args.action==='show'||args.action==='update')&&typeof args.message==='string'&&args.message.length<=2048&&notices.size<32){const tone=['info','success','warning','error','progress'].includes(String(args.tone))?args.tone as 'info':undefined,duration=typeof args.duration==='number'&&args.duration>=0&&args.duration<=3600000?args.duration:undefined;const previous=notices.get(args.key);if(previous)previous.update(args.message,{tone,duration});else notices.set(args.key,notify(args.message,{tone,duration}));}else throw Error('invalid_argument');reply={ok:true,result:null};
    }else if(input.operation==='view.menu'&&object(args)&&Array.isArray(args.keys)&&Object.hasOwn(args,'input')&&typeof args.x==='number'&&Number.isFinite(args.x)&&typeof args.y==='number'&&Number.isFinite(args.y)){
     if(!showing.current||!frame.current)throw Error('view_unavailable');
     if(menuPending)throw Error('limit_exceeded');
     const opened=await hostInvoke<{id:string;items:{key:string;title:{zh:string;en:string};group:string;disabled:boolean}[]}>('platform.views.menu.open',{surfaceId,keys:args.keys,input:args.input});
     if(opened.ok&&opened.result&&(closed||!showing.current||!frame.current)){void hostInvoke('platform.views.menu.close',{surfaceId,id:opened.result.id}).catch(()=>{});throw Error('view_unavailable');}
     if(!opened.ok||!opened.result)reply=opened;else{const value=opened.result,rect=frame.current!.getBoundingClientRect();reply=await new Promise<Reply>(resolve=>{menuPending=true;let selected=false;const finish=(reply:Reply)=>{clearTimeout(menuTimer);menuPending=false;resolve(reply);};menuTimer=setTimeout(()=>menuRef.current.close(),55000);menuRef.current({x:rect.left+Math.max(0,Math.min(rect.width,args.x as number)),y:rect.top+Math.max(0,Math.min(rect.height,args.y as number)),returnFocus:frame.current!,label:translate(localeRef.current, "workbench.componentMenu"),actions:value.items.map(item=>({key:item.key,label:item.title[localeRef.current],group:item.group,disabled:item.disabled,run:()=>{selected=true;void hostInvoke('platform.views.menu.invoke',{surfaceId,id:value.id,key:item.key}).then(finish,()=>finish({ok:false,code:'plugin_outcome_unknown'}));}})),onDismiss:()=>{if(!selected)void hostInvoke('platform.views.menu.close',{surfaceId,id:value.id}).finally(()=>finish({ok:true,result:null}));}});});}
    }else reply={ok:false,code:'invalid_argument'};
    if(closed)return;
    if(reply?.ok&&object(reply.result)&&reply.result.state==='client-required'&&typeof reply.result.uri==='string'&&view.clientCapabilities?.includes('system.links.open')){const url=new URL(reply.result.uri);if(card||!showing.current||!['https:','http:'].includes(url.protocol)||url.username||url.password||!navigator.userActivation.isActive)reply={ok:false,code:'plugin_ui_unavailable'};else{if(mobileHost)await openMobileLink(url.href);else window.open(url.href,'_blank','noopener,noreferrer');reply={ok:true,result:{state:'requested'}};}}
    if(!reply?.ok)send({requestId,error:reply?.code??'capability_unavailable',...(reply?.code==='unknown'||reply?.code==='plugin_outcome_unknown'?{outcome:'unknown'}:{})});
    else {const result={requestId,result:reply.result??null};if(bounded(JSON.stringify(result),viewFrameBudget))send(result);else send({requestId,error:writing?'plugin_outcome_unknown':'body_too_large',...(writing?{outcome:'unknown'}:{})});}
   }catch{send({requestId,error:writing?'plugin_outcome_unknown':'view_unavailable',...(writing?{outcome:'unknown'}:{})});}finally{pending--;}
  };
  const connect=(event:MessageEvent)=>{
   if(event.source!==frame.current?.contentWindow||event.origin!=='null'||event.ports.length||event.data!=='reeflat-ready'||port)return;
   const channel=new MessageChannel();port=channel.port1;
   port.onmessage=event=>{
    if(closed)return;
    if(event.data==='reeflat-mounted')complete.current?.();
    else if(event.data==='reeflat-runtime-failed'){if(card)setFailed(true);else isolateExtension(row,'runtime_failed');}
    else void receive(event.data);
   };
   frame.current.contentWindow!.postMessage('reeflat-connect','*',[channel.port2]);publish();
  };
  window.addEventListener('message',connect);const off=onBrowserPresentation(refreshAppearance);
  return()=>{closed=true;conflictLifetime.abort();publishState.current=null;updatePresentation.current=null;clearTimeout(menuTimer);if(menuPending)menuRef.current.close();window.removeEventListener('message',connect);off();port?.close();for(const notice of notices.values())notice.close();};
 },[view.surfaceId,view.generation,document]);
 useEffect(()=>publishState.current?.(),[view.contentRevision,view.readOnly]);
 useLayoutEffect(()=>{publishState.current?.();},[locale,visible,size,options]);
 useEffect(()=>{
  if(!document||!frame.current)return;
  if(tauriHost){
   const target=frame.current;
   let active=true;
   void renderTauriView(view,document).then(url=>{if(active)target.src=url;}).catch(()=>{if(active)setFailed(true);});
   return()=>{active=false;};
  }
  if(mobileHost){let current=true,id='';void renderMobileDocument(document).then(value=>{id=value.id;if(current&&frame.current)frame.current.src=value.url;else void releaseMobileDocument(id);}).catch(()=>{if(current)setFailed(true);});return()=>{current=false;if(id)void releaseMobileDocument(id);};}
  const form=window.document.createElement('form');form.method='POST';form.action='/api/views/render';form.target=frame.current.name;form.hidden=true;for(const [name,value]of Object.entries({accessToken:sessionStorage.getItem('reeflat_session_token')??'',document})){const field=window.document.createElement('input');field.type='hidden';field.name=name;field.value=value;form.append(field);}window.document.body.append(form);form.submit();form.remove();
 },[document,view.surfaceId,view.generation]);
 return failed?<p role="alert">{translate(locale, "workbench.cannotLoadComponentResourcesDataIsKept")}</p>:document?<iframe ref={frame} title={view.moduleKey} name={'reeflat-plugin-'+view.surfaceId} sandbox="allow-scripts" allow="" hidden={!visible} data-rf-part="browser-plugin-view"/>:<p role="status">{translate(locale, "workbench.opening")}</p>;
}
