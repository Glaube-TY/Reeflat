import {translate} from '../../../packages/i18n/messages.mts';
import {useUpdate} from './updates';
import {hasUpdate} from './update-state';
import {useLayoutEffect,useRef,useState,type KeyboardEvent,type ReactNode} from 'react';
import {useLayer} from './overlays';
import {createPortal} from 'react-dom';
import {SidebarResizeHandle} from '../../../sdk/plugin/sidebar-react.js';
import {Icon} from '../../../sdk/plugin/icons-react.js';
export const settingsTabs=[
 {key:'general',label:'settings.section.general',icon:'reeflat-settings',group:'settings.app'},
 {key:'agent',label:'settings.section.agent',icon:'reeflat-assistant',group:'settings.app'},
 {key:'data',label:'settings.section.data',icon:'reeflat-database',group:'settings.dataAndSync'},
 {key:'extensions',label:'settings.section.extensions',icon:'reeflat-component',group:'settings.app'},
 {key:'account',label:'account.title',icon:'reeflat-account',group:'settings.dataAndSync'},
 {key:'sync',label:'settings.section.sync',icon:'reeflat-sync',group:'settings.dataAndSync'},
 {key:'files',label:'settings.section.files',icon:'reeflat-file-access',group:'settings.accessAndApi'},
 {key:'network',label:'settings.section.network',icon:'reeflat-network',group:'settings.accessAndApi'},
 {key:'api',label:'settings.section.api',icon:'reeflat-api',group:'settings.accessAndApi'},
 {key:'about',label:'settings.section.about',icon:'reeflat-info',group:'settings.product'},
] as const;
export type SettingsTab=typeof settingsTabs[number]['key'];
function revealTab(list:HTMLDivElement,selected:Element,compact:boolean){
 const bounds=list.getBoundingClientRect(),target=selected.getBoundingClientRect();
 if(compact){
  const left=bounds.left+list.clientLeft;
  list.scrollLeft+=Math.min(0,target.left-left)+Math.max(0,target.right-left-list.clientWidth);
 }else{
  const top=bounds.top+list.clientTop;
  list.scrollTop+=Math.min(0,target.top-top)+Math.max(0,target.bottom-top-list.clientHeight);
 }
}

export function SettingsWindow({open,locale,tab,onTabChange,onClose,feedback,children}:{open:boolean;locale:'zh'|'en';tab:SettingsTab;onTabChange:(tab:SettingsTab)=>void;onClose:()=>void;feedback:ReactNode;children:ReactNode}){
 const updateAvailable=hasUpdate(useUpdate());
 const root=useRef<HTMLDialogElement>(null),[compact,setCompact]=useState(false),zh=locale==='zh';
 const tabList=useRef<HTMLDivElement>(null);
 useLayoutEffect(()=>{
  const dialog=root.current!,observer=new ResizeObserver(([entry])=>setCompact(entry.contentRect.width<=600));
  observer.observe(dialog);return()=>observer.disconnect();
 },[]);
 useLayer(root,open,{modal:true,dismissAnchoredLayers:true,returnFocus:()=>document.querySelector<HTMLElement>('[data-rf-part=workspaces-entry]')??document.querySelector<HTMLElement>('[data-rf-part=sidebar-footer] button[aria-haspopup=dialog]'),onDismiss:()=>onClose(),initialFocus:'[role=tab][aria-selected=true]'});
 useLayoutEffect(()=>{
  if(!open)return;
  const list=tabList.current!,selected=list.querySelector('[aria-selected=true]');
  if(selected)revealTab(list,selected,compact);
 },[open,tab,compact]);
 const tabKey=(event:KeyboardEvent<HTMLDivElement>)=>{
  if(event.nativeEvent.isComposing||event.altKey||event.ctrlKey||event.metaKey)return;
  const buttons=Array.from(event.currentTarget.querySelectorAll<HTMLButtonElement>('[role=tab]')),index=buttons.indexOf(document.activeElement as HTMLButtonElement);
  if(index<0)return;
  const next=event.key===(compact?'ArrowRight':'ArrowDown')?(index+1)%buttons.length:event.key===(compact?'ArrowLeft':'ArrowUp')?(index+buttons.length-1)%buttons.length:event.key==='Home'?0:event.key==='End'?buttons.length-1:-1;
  if(next>=0){
   event.preventDefault();
   buttons[next].focus({preventScroll:true});
   buttons[next].click();
   if(index===next)revealTab(event.currentTarget,buttons[next],compact);
  }
 };
 return createPortal(<dialog ref={root} id="settings-window" data-rf-ui="dialog" data-rf-part="settings" data-compact={compact} aria-label={translate(zh, "settings.settings")}>
  <div ref={tabList} role="tablist" aria-label={translate(zh, "settings.settingsCategories")} aria-orientation={compact?'horizontal':'vertical'} data-rf-part="settings-tabs" onKeyDown={tabKey}>
   {settingsTabs.map(item=><button type="button" key={item.key} role="tab" id={'settings-tab-'+item.key} aria-controls={'settings-page-'+item.key} aria-selected={tab===item.key} tabIndex={tab===item.key?0:-1} onClick={()=>onTabChange(item.key)}><Icon name={item.icon}/><span>{translate(locale, item.label)}{item.key==='about'&&updateAvailable&&<span data-rf-part="update-dot" role="img" aria-label={translate(locale,'settings.updateBadge')}/>}</span></button>)}
   {!compact&&<SidebarResizeHandle name="settings-nav" label={translate(zh, "settings.resizeSettingsSidebar")} min={120} max={360}/>}
  </div>
  <div data-rf-part="settings-body">
   {feedback}
   {children}
  </div>
 </dialog>,document.body);
}
