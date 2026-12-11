import {useEffect,useLayoutEffect,useMemo,useState} from 'react';
import {SystemBars,SystemBarsStyle} from '@capacitor/core';
import {mobileHost,setMobileSurfaceBackground} from './mobile';
import type {PluginRow} from './native';
import {browserTheme,browserIcons} from './browser-appearance';
import {applyIconPack} from '../../../sdk/plugin/icons.js';
import {createViewPresentation} from './view-presentation';
export {Icon} from '../../../sdk/plugin/icons-react.js';

export const defaultTheme='reeflat-default';

export function useAppearance(rows:PluginRow[],key:string,iconKey:string,mode:string,context:string|undefined,locale:'zh'|'en'){
 const [failed,setFailed]=useState(false),[loading,setLoading]=useState(false),[presentationFailed,setPresentationFailed]=useState(false);
 const viewPresentation=useMemo(()=>context?createViewPresentation(context,setPresentationFailed):undefined,[context]);
 const row=rows.find(row=>row.key===key&&row.installed&&row.enabled&&row.registered&&row.available!==false&&row.kind==='theme');
 const iconRow=rows.find(row=>row.key===iconKey&&row.installed&&row.enabled&&row.registered&&row.available!==false&&row.kind==='icons');
 const [icons,setWebIcons]=useState<Record<string,string>>({}),[webIconsFailed,setWebIconsFailed]=useState(false),[webIconsLoading,setWebIconsLoading]=useState(false);
 const iconsFailed=webIconsFailed||iconKey!==defaultTheme&&!iconRow?.appearance;
 useEffect(()=>{let current=true;setWebIcons({});setWebIconsFailed(false);setWebIconsLoading(!!iconRow);if(iconRow)void browserIcons(iconRow).then(value=>{if(current)setWebIcons(value);}).catch(()=>{if(current)setWebIconsFailed(true);}).finally(()=>{if(current)setWebIconsLoading(false);});return()=>{current=false;};},[iconRow?.context,iconRow?.installationId,iconRow?.revision,iconRow?.registered]);
 useLayoutEffect(()=>{document.documentElement.dataset.rfMode=mode;return()=>{delete document.documentElement.dataset.rfMode;};},[mode]);
 useLayoutEffect(()=>{
  if(!mobileHost)return;
  const system=matchMedia('(prefers-color-scheme: dark)');
  const canvas=document.createElement('canvas');canvas.width=1;canvas.height=1;
  const pixel=canvas.getContext('2d',{alpha:false});
  let lastColor=-1;
  const update=()=>{
   const dark=mode==='dark'||mode!=='light'&&system.matches;
   void SystemBars.setStyle({style:dark?SystemBarsStyle.Dark:SystemBarsStyle.Light}).catch(()=>{});
   if(pixel){
    pixel.fillStyle=dark?'#111317':'#f2f3f5';
    pixel.fillRect(0,0,1,1);
    pixel.fillStyle=getComputedStyle(document.documentElement).backgroundColor;
    pixel.fillRect(0,0,1,1);
    const [red,green,blue]=pixel.getImageData(0,0,1,1).data;
    const rgb=red*65536+green*256+blue;
    if(rgb!==lastColor){lastColor=rgb;void setMobileSurfaceBackground(rgb).catch(()=>{lastColor=-1;});}
   }
  };
  update();
  system.addEventListener('change',update);
  window.addEventListener('reeflat-appearance',update);
  return()=>{system.removeEventListener('change',update);window.removeEventListener('reeflat-appearance',update);};
 },[mode]);
 useEffect(()=>{
  setFailed(false);setLoading(false);
  if(key===defaultTheme)return;
  if(!row?.appearance?.entry){setFailed(true);return;}
  let current=true,settled=false;const style=document.createElement('style');style.dataset.rfTheme=key;const finish=(ok:boolean)=>{if(!current||settled)return;settled=true;clearTimeout(timer);setLoading(false);setFailed(!ok);if(!ok)style.remove();window.dispatchEvent(new Event('reeflat-appearance'));};const timer=setTimeout(()=>finish(false),10000);style.onload=()=>finish(true);style.onerror=()=>finish(false);setLoading(true);void browserTheme(row).then(css=>{if(!current)return;style.textContent=css;document.head.append(style);}).catch(()=>finish(false));return()=>{current=false;clearTimeout(timer);style.onload=null;style.onerror=null;style.remove();window.dispatchEvent(new Event('reeflat-appearance'));};
 },[key,row?.context,row?.installationId,row?.revision,row?.registered]);
 useEffect(()=>{applyIconPack({id:JSON.stringify(icons),names:Object.keys(icons),resolve:name=>Object.hasOwn(icons,name)?icons[name]:undefined});},[icons]);
 useEffect(()=>()=>applyIconPack(null),[]);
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
  viewPresentation?.configure({language:locale,icons:iconRow?{key:iconRow.key,installationId:iconRow.installationId,revision:iconRow.revision}:null});
 },[viewPresentation,locale,iconRow?.key,iconRow?.installationId,iconRow?.revision,key,mode,row?.installationId,row?.revision]);
 useEffect(()=>{
  if(!viewPresentation||!row)return;
  // A custom theme can change public variables through viewport media queries.
  window.addEventListener('resize',viewPresentation.invalidate);
  return()=>window.removeEventListener('resize',viewPresentation.invalidate);
 },[viewPresentation,!!row]);
 return {icons,failed,loading,iconsFailed,iconsLoading:webIconsLoading,presentationFailed,viewPresentation};
}
