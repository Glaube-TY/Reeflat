import {useEffect,useState} from 'react';
import {Icon} from '../../../sdk/plugin/icons-react.js';
import {hostInvoke,type PluginRow} from './native';
import './plugin-app-icon.css';

const images=new WeakMap<PluginRow,Promise<string|undefined>>();
const maxEncodedIconLength=Math.ceil(256*1024/3)*4;

async function readAppIcon(row:PluginRow){
 const reply=await hostInvoke<{mime:string;base64:string}>('platform.plugins.resources.read',{
  context:row.context,key:row.key,installationId:row.installationId,installationRevision:row.revision,path:row.appIcon,
 });
 if(!reply.ok||!reply.result)return;
 const {mime,base64}=reply.result;
 if(!['image/webp','image/png','image/svg+xml'].includes(mime)||!base64||base64.length>maxEncodedIconLength)return;
 return 'data:'+mime+';base64,'+base64;
}

export function PluginAppIcon({row,iconKey,size}:{row:PluginRow;iconKey:string;size?:number}){
 const [image,setImage]=useState<{row:PluginRow;source:string}>();
 useEffect(()=>{
  if(!row.installed||row.issue||!row.appIcon)return;
  let active=true;
  const pending=images.get(row)??readAppIcon(row).catch(()=>undefined);
  images.set(row,pending);
  void pending.then(source=>{if(active&&source)setImage({row,source});});
  return ()=>{active=false;};
 },[row]);
 if(image?.row!==row)return <Icon name={iconKey} size={size}/>;
 return <img data-rf-part="plugin-app-icon" src={image.source} alt="" draggable={false} onError={()=>setImage(undefined)}/>;
}
