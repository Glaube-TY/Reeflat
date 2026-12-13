import {useCallback,useEffect,useRef,useState,type ComponentProps} from 'react';
import {translate} from '../../../packages/i18n/messages.mts';
import {MobileSummaryIcon} from '../../../packages/ui/src/summary-react';
import {PluginPanel} from './PluginManager';
import {PluginAppIcon} from './PluginAppIcon';
import type {HomeCard} from './mobile-home';
import type {PluginRow} from './native';
import './mobile-bento.css';

type Props={
 records:PluginRow[];locale:'zh'|'en';active:boolean;
 registerGuard:ComponentProps<typeof PluginPanel>['registerGuard'];
 onOpen:(moduleKey:string,viewKey:string)=>Promise<void>;
};

function Card({card,instance,records,locale,active,registerGuard,onOpen}:Props&{card:HomeCard;instance:number}){
 const frame=useRef<HTMLDivElement>(null),guards=useRef(new Set<()=>Promise<boolean>>());
 const [inView,setInView]=useState(false),[retained,setRetained]=useState(false);
 const visible=active&&inView;
 const protect=useCallback<Props['registerGuard']>((id,check)=>{
  guards.current.add(check);
  const release=registerGuard(id,check);
  return ()=>{guards.current.delete(check);release();};
 },[registerGuard]);
 useEffect(()=>{
  const observer=new IntersectionObserver(entries=>setInView(entries.at(-1)?.isIntersecting===true));
  observer.observe(frame.current!);
  return ()=>observer.disconnect();
 },[]);
 useEffect(()=>{
  if(visible){setRetained(true);return;}
  if(!retained)return;
  let cancelled=false;
  const timer=window.setTimeout(async()=>{
   for(const check of guards.current)if(cancelled||!await check().catch(()=>false))return;
   if(!cancelled)setRetained(false);
  },5000);
  return ()=>{cancelled=true;window.clearTimeout(timer);};
 },[visible,retained]);
 const [moduleKey,viewKey]=card.view.split('/');
 const row=records.find(item=>item.key===moduleKey&&item.installed&&item.enabled&&item.registered&&!item.issue&&item.available!==false);
 const view=row?.views.find(item=>item.key===viewKey&&item.role==='secondary'&&item.available!==false&&item.hosts.includes('mobileBento')&&item.bento?.sizes.includes(card.size));
 const optionsValid=Object.entries(card.options??{}).every(([key,text])=>typeof text==='string'&&
  view?.bento?.options?.some(field=>field.key===key&&Array.from(text).length<=field.maxLength));
 const target=view&&optionsValid&&(view.maxInstances===null||instance<=view.maxInstances)?view.targetViewKey:undefined;
 return <div ref={frame} data-rf-part="mobile-card" data-card-id={card.id} data-size={card.size}>
  {!row||!view||!target?<p role="status">{translate(locale,'workbench.theComponentIsUnavailable')}</p>
   :(visible||retained)&&<MobileSummaryIcon value={<PluginAppIcon row={row} iconKey={view.iconKey} size={16}/>}>
    <PluginPanel key={card.view} entry={{mount:'mobileBento',cardId:card.id,moduleKey,viewKey}} row={row} locale={locale}
     active visible={visible} editing={false} registerGuard={protect} size={card.size} options={card.options} openPrimary={()=>onOpen(moduleKey,target)}/>
   </MobileSummaryIcon>}
 </div>;
}

export function MobileBento({cards,...props}:Props&{cards:HomeCard[]}){
 const [foreground,setForeground]=useState(!document.hidden);
 useEffect(()=>{
  const refresh=()=>setForeground(!document.hidden);
  document.addEventListener('visibilitychange',refresh);
  return ()=>document.removeEventListener('visibilitychange',refresh);
 },[]);
 const instances=new Map<string,number>();
 return <div data-rf-part="mobile-bento">
  {cards.map(card=>{
   const instance=(instances.get(card.view)??0)+1;
   instances.set(card.view,instance);
   return <Card key={card.id} {...props} active={props.active&&foreground} card={card} instance={instance}/>;
  })}
 </div>;
}
