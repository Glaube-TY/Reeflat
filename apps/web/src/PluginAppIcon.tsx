import {useEffect,useRef,useState} from 'react';
import {Icon} from '../../../sdk/plugin/icons-react.js';
import {hostInvoke,type PluginRow} from './native';
import './plugin-app-icon.css';

type Listener={visible:boolean;accept:(source?:string)=>void};
type Load={key:string;row:PluginRow;listeners:Set<Listener>;running:boolean;retries:number;timer?:ReturnType<typeof setTimeout>};
const images=new Map<string,string|null>();
const loads=new Map<string,Load>();
const maxBytes=256*1024;
let epoch=0,bytes=0,active=0;
let session=new AbortController();

export function clearPluginAppIconCache(){
 epoch++;
 for(const load of loads.values())clearTimeout(load.timer);
 loads.clear();
 images.clear();
 bytes=0;
 session.abort();
 session=new AbortController();
}

function cache(key:string,source:string|null){
 bytes-=images.get(key)?.length??0;
 images.delete(key);
 images.set(key,source);
 bytes+=source?.length??0;
 while(images.size>64||bytes>6*1024*1024){
  const oldest=images.keys().next().value!;
  bytes-=images.get(oldest)?.length??0;
  images.delete(oldest);
 }
}

function pump(){
 while(active<2){
  let next:Load|undefined;
  for(const load of loads.values()){
   if(load.running||load.timer!==undefined||!load.listeners.size)continue;
   next??=load;
   if([...load.listeners].some(listener=>listener.visible)){next=load;break;}
  }
  if(!next)return;
  next.running=true;
  active++;
  void readAppIcon(next).finally(()=>{
   active--;
   next.running=false;
   pump();
  });
 }
}

async function readAppIcon(load:Load){
 const {key,row,listeners}=load;
 let source:string|undefined,retry:number|undefined;
 try{
  const reply=await hostInvoke<{mime:string;base64:string}>('platform.plugins.resources.read',{
   context:row.context,key:row.key,installationId:row.installationId,installationRevision:row.revision,path:row.appIcon,
  },false,session.signal);
  if(reply.ok&&reply.result){
   const {mime,base64}=reply.result;
   if(['image/webp','image/png','image/svg+xml'].includes(mime)&&typeof base64==='string'&&base64&&base64.length<=Math.ceil(maxBytes/3)*4&&atob(base64).length<=maxBytes){
    source='data:'+mime+';base64,'+base64;
   }
  }else if(['busy','plugin_busy','service_unavailable'].includes(reply.code??''))retry=reply.retryAfterMs??0;
 }catch(error){if(error instanceof TypeError)retry=0;}
 if(loads.get(key)!==load)return;
 if(retry!==undefined&&listeners.size&&load.retries<3){
  const backoff=(250+Math.random()*250)*2**load.retries++;
  load.timer=setTimeout(()=>{load.timer=undefined;pump();},Math.max(retry,backoff));
  return;
 }
 loads.delete(key);
 if(source)cache(key,source);
 for(const listener of listeners)listener.accept(source);
}

function subscribe(key:string,row:PluginRow,element:Element|null,accept:Listener['accept']){
 if(images.has(key)){
  accept(images.get(key)??undefined);
  return;
 }
 let load=loads.get(key);
 if(!load){
  load={key,row,listeners:new Set(),running:false,retries:0};
  loads.set(key,load);
 }
 let observer:IntersectionObserver|undefined;
 const listener:Listener={visible:true,accept:source=>{observer?.disconnect();accept(source);}};
 if(element&&typeof IntersectionObserver!=='undefined'){
  const rect=element.getBoundingClientRect();
  listener.visible=rect.bottom>0&&rect.right>0&&rect.top<innerHeight&&rect.left<innerWidth;
  observer=new IntersectionObserver(([entry])=>{listener.visible=entry.isIntersecting;});
  observer.observe(element);
 }
 load.listeners.add(listener);
 queueMicrotask(pump);
 return ()=>{
  observer?.disconnect();
  load.listeners.delete(listener);
  if(!load.listeners.size&&!load.running&&loads.get(key)===load){
   clearTimeout(load.timer);
   loads.delete(key);
  }
 };
}

export function PluginAppIcon({row,iconKey,size}:{row:PluginRow;iconKey:string;size?:number}){
 const scope=epoch;
 const key=row.installed&&!row.issue&&row.appIcon?JSON.stringify([scope,row.context,row.key,row.installationId,row.revision,row.appIcon]):'';
 const [image,setImage]=useState<{key:string;source?:string}>();
 const placeholder=useRef<HTMLSpanElement>(null);
 useEffect(()=>{
  if(key)return subscribe(key,row,placeholder.current?.firstElementChild??null,source=>setImage({key,source}));
 },[key]);
 const fallback=<Icon name={iconKey} size={size}/>;
 if(!key)return fallback;
 if(image?.key!==key)return <span style={{display:'contents'}} ref={placeholder}>{fallback}</span>;
 if(!image.source)return fallback;
 return <img data-rf-part="plugin-app-icon" src={image.source} alt="" draggable={false} onError={()=>{
  if(scope===epoch)cache(key,null);
  setImage({key});
 }}/>;
}
