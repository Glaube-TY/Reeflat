import {translate} from '../../../packages/i18n/messages.mts';
import {useEffect,useState,type ReactNode,type RefObject} from 'react';
import {MobilePage} from '../../../sdk/plugin/page-react';
import type {PageControl} from '../../../sdk/plugin/page.js';
import {Icon} from '../../../sdk/plugin/icons-react';
import {settingsTabs,type SettingsTab} from './SettingsWindow';

const groups=['settings.app','settings.dataAndSync','settings.accessAndApi','settings.product'] as const;

export function MobileSettings({open,onOpenChange,onPresenceChange,tab,onTabChange,locale,control,beforeClose,feedback,children}:{open:boolean;onOpenChange:(open:boolean)=>void;onPresenceChange:(present:boolean)=>void;tab:SettingsTab|null;onTabChange:(tab:SettingsTab|null)=>void;locale:'zh'|'en';control:RefObject<PageControl|null>;beforeClose:()=>Promise<boolean>;feedback:ReactNode;children:ReactNode}){
 const [detailOpen,setDetailOpen]=useState(false),[detailPresent,setDetailPresent]=useState(false),zh=locale==='zh';
 useEffect(()=>{if(tab)setDetailOpen(true);},[tab]);
 const category=settingsTabs.find(item=>item.key===tab);
 return <MobilePage compact open={open} onOpenChange={onOpenChange} onPresenceChange={onPresenceChange} beforeClose={beforeClose} control={control} title={translate(zh, "settings.settings")} backLabel={translate(zh, "settings.backToComponent")} underlayInert={detailPresent} subpage={
  <MobilePage compact open={detailOpen} onOpenChange={setDetailOpen} onPresenceChange={present=>{setDetailPresent(present);if(!present)onTabChange(null);}} beforeClose={beforeClose} title={category?translate(locale, category.label):(translate(zh, "settings.settings"))} headingId={tab?'settings-tab-'+tab:undefined} backLabel={translate(zh, "settings.backToSettings")}><div data-rf-part="mobile-settings-content">{feedback}{children}</div></MobilePage>
 }>
  <div data-rf-part="mobile-settings-menu">
   {groups.map(group=><ul key={group} data-rf-ui="mobile-settings-group" aria-label={translate(locale, group)}>
    {settingsTabs.filter(item=>item.group===group).map(item=><li key={item.key}>
     <button type="button" data-rf-variant="ghost" onClick={()=>{onTabChange(item.key);setDetailOpen(true);}}>
      <span data-rf-part="mobile-row-icon"><Icon name={item.icon}/></span><span data-rf-part="setting-label">{translate(locale, item.label)}</span><Icon name="reeflat-chevron-right"/>
     </button>
    </li>)}
   </ul>)}
  </div>
 </MobilePage>;
}
