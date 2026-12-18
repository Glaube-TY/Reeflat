import {useEffect,useLayoutEffect,useMemo,useState} from 'react';
import {mobileHost,setMobileSurfaceAppearance} from './mobile';
import {isolateExtension,type PluginRow} from './native';
import {trackExtensionLoad} from './extension-loading';
import {browserTheme} from './browser-appearance';
import {applyIconPack} from '../../../sdk/plugin/icons.js';
import {createViewPresentation} from './view-presentation';
export {Icon} from '../../../sdk/plugin/icons-react.js';

export const defaultTheme='reeflat-default';

export function useAppearance(rows:PluginRow[],key:string,mode:string,context:string|undefined,locale:'zh'|'en'){
 const [presentationFailed,setPresentationFailed]=useState(false);
 const viewPresentation=useMemo(()=>context?createViewPresentation(context,setPresentationFailed):undefined,[context]);
 const row=rows.find(row=>row.key===key&&row.installed&&row.enabled&&row.registered&&row.available!==false&&!row.issue&&row.kind==='theme'&&row.appearance);
 const identity=useMemo(()=>({key}),[context,key,row?.context,row?.installationId,row?.revision]);
 const [settled,setSettled]=useState<{identity:typeof identity;failed:boolean}>();
 const loading=!!row&&settled?.identity!==identity;
 const failed=key!==defaultTheme&&(!row||!loading&&!!settled?.failed);
 const withIcons=row&&!loading&&!failed&&Object.keys(row.appearance!.icons).length>0;
 useLayoutEffect(()=>{
  if(!mobileHost)return;
  const canvas=document.createElement('canvas');canvas.width=1;canvas.height=1;
  const pixel=canvas.getContext('2d',{alpha:false});
  let lastColor=-1;
  const update=()=>{
   const dark=mode==='dark'||mode==='system'&&getComputedStyle(document.documentElement).colorScheme==='dark';
   let rgb=dark?0x111317:0xf2f3f5;
   if(pixel){
    pixel.fillStyle=dark?'#111317':'#f2f3f5';
    pixel.fillRect(0,0,1,1);
    pixel.fillStyle=getComputedStyle(document.documentElement).backgroundColor;
    pixel.fillRect(0,0,1,1);
    const [red,green,blue]=pixel.getImageData(0,0,1,1).data;
    rgb=red*65536+green*256+blue;
   }
   if(rgb!==lastColor){lastColor=rgb;void setMobileSurfaceAppearance(rgb,!dark).catch(()=>{lastColor=-1;});}
  };
  update();
  window.addEventListener('reeflat-appearance',update);
  return()=>window.removeEventListener('reeflat-appearance',update);
 },[mode]);
 useLayoutEffect(()=>{
  if(!row)return;
  let current=true;
  const style=document.createElement('style');
  style.dataset.rfTheme=key;
  style.media='not all';
  const finish=(failure?:'extension_timeout'|'load_failed',images?:Record<string,string>)=>{
   if(!current)return;
   current=false;
   complete();
   if(failure){
    style.remove();
    isolateExtension(row,failure);
   }else{
    style.media='all';
    if(images&&Object.keys(images).length)applyIconPack({id:JSON.stringify([row.context,row.installationId,row.revision]),names:Object.keys(images),resolve:name=>Object.hasOwn(images,name)?images[name]:undefined});
   }
   setSettled({identity,failed:!!failure});
   window.dispatchEvent(new Event('reeflat-appearance'));
  };
  const complete=trackExtensionLoad(()=>finish('extension_timeout'),10000);
  void browserTheme(row).then(({css,images})=>{
   if(!current)return;
   if(!css){finish(undefined,images);return;}
   style.onload=()=>finish(undefined,images);
   style.onerror=()=>finish('load_failed');
   style.textContent=css;
   document.head.append(style);
  }).catch(()=>finish('load_failed'));
  return()=>{
   current=false;complete();style.onload=null;style.onerror=null;
   style.remove();applyIconPack(null);
   window.dispatchEvent(new Event('reeflat-appearance'));
  };
 },[identity]);
 useLayoutEffect(()=>{
  if(!viewPresentation)return;
  const stop=viewPresentation.start(),invalidate=viewPresentation.invalidate;
  const media=[matchMedia('(prefers-color-scheme: dark)'),matchMedia('(prefers-reduced-motion: reduce)')];
  for(const query of media)query.addEventListener('change',invalidate);
  window.addEventListener('reeflat-appearance',invalidate);
  return()=>{
   stop();
   for(const query of media)query.removeEventListener('change',invalidate);
   window.removeEventListener('reeflat-appearance',invalidate);
  };
 },[viewPresentation]);
 useLayoutEffect(()=>{
  viewPresentation?.configure({language:locale,icons:withIcons?{key:row.key,installationId:row.installationId,revision:row.revision}:null});
 },[viewPresentation,locale,withIcons,identity,mode]);
 useEffect(()=>{
  if(!viewPresentation||!row)return;
  // A custom theme can change public variables through viewport media queries.
  window.addEventListener('resize',viewPresentation.invalidate);
  return()=>window.removeEventListener('resize',viewPresentation.invalidate);
 },[viewPresentation,!!row]);
 return {failed,loading,presentationFailed,viewPresentation};
}
