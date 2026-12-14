import {translate} from '../../../packages/i18n/messages.mts';
import {useUpdate} from './updates';
import {hasUpdate} from './update-state';
import {useLayoutEffect,useRef,useState,type ReactNode} from 'react';
import {MobilePage} from '../../../sdk/plugin/page-react';
import {Icon} from '../../../sdk/plugin/icons-react';
import {settingsTabs,type SettingsTab} from './SettingsWindow';

const groups=['settings.app','settings.dataAndSync','settings.accessAndApi','settings.product'] as const;
type Path=(SettingsTab|null)[];

export function visitSetting(path:Path,target:SettingsTab|null){
 const index=path.indexOf(target);
 return index<0?[...path,target]:path.slice(0,index+1);
}

export function MobileSettings({open,onOpenChange,onPresenceChange,path,onTabChange,locale,source,beforeClose,feedback,children}:{open:boolean;onOpenChange:(open:boolean)=>void;onPresenceChange:(present:boolean)=>void;path:Path;onTabChange:(tab:SettingsTab|null)=>void;locale:'zh'|'en';source:string;beforeClose:()=>boolean;feedback:ReactNode;children:ReactNode}){
 const updateAvailable=hasUpdate(useUpdate());
 const tab=path.at(-1),previous=path.at(-2),directory=path[0]===null;
 const [leaving,setLeaving]=useState(false);
 const row=useRef<HTMLButtonElement|null>(null),lastTab=useRef(tab);
 const label=(key:SettingsTab|null)=>translate(locale,settingsTabs.find(item=>item.key===key)?.label??'settings.settings');
 useLayoutEffect(()=>{
  const changed=lastTab.current&&lastTab.current!==tab;
  lastTab.current=tab;
  if(!tab&&open)row.current?.focus({preventScroll:true});
  if(tab&&open&&changed)document.getElementById('settings-tab-'+tab)?.closest('[data-rf-part=mobile-page-base]')?.querySelector('button')?.focus({preventScroll:true});
 },[open,tab]);
 const leaveDetail=()=>{
  if(!beforeClose())return false;
  if(!previous)return true;
  onTabChange(previous);
  return false;
 };
 const detail=tab&&<MobilePage compact open={open&&!leaving} onOpenChange={next=>{if(directory)setLeaving(!next);else onOpenChange(next);}}
  onPresenceChange={present=>{
   if(!directory)onPresenceChange(present);
   else if(!present){setLeaving(false);onTabChange(null);}
  }} beforeClose={leaveDetail} title={label(tab)} headingId={'settings-tab-'+tab}
  backLabel={translate(locale,'workbench.mobileBackTo',[previous===undefined?source:label(previous)])}>
  <div data-rf-part="mobile-settings-content">{feedback}{children}</div>
 </MobilePage>;
 if(!directory)return detail;
 return <MobilePage compact open={open} onOpenChange={onOpenChange} onPresenceChange={onPresenceChange} beforeClose={beforeClose}
  title={label(null)} backLabel={translate(locale,'workbench.mobileBackTo',[source])} underlayInert={!!tab} subpage={detail}>
  <div data-rf-part="mobile-settings-menu">
   {groups.map(group=><ul key={group} data-rf-ui="mobile-settings-group" aria-label={translate(locale, group)}>
    {settingsTabs.filter(item=>item.group===group).map(item=><li key={item.key}>
     <button type="button" data-rf-variant="ghost" onClick={event=>{row.current=event.currentTarget;onTabChange(item.key);}}>
      <span data-rf-part="mobile-row-icon"><Icon name={item.icon}/></span><span data-rf-part="setting-label">{translate(locale, item.label)}{item.key==='about'&&updateAvailable&&<span data-rf-part="update-dot" role="img" aria-label={translate(locale,'settings.updateBadge')}/>}</span><Icon name="reeflat-chevron-right"/>
     </button>
    </li>)}
   </ul>)}
  </div>
 </MobilePage>;
}
