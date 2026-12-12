import {useCallback,useEffect,useRef,useState,type ComponentProps} from 'react';
import {translate} from '../../../packages/i18n/messages.mts';
import {PluginPanel} from './PluginManager';
import {mobileHome} from './mobile-home';
import type {PluginRow} from './native';
import './mobile-bento.css';

type Props={
 records:PluginRow[];locale:'zh'|'en';active:boolean;
 registerGuard:ComponentProps<typeof PluginPanel>['registerGuard'];
 onOpen:(moduleKey:string,viewKey:string)=>Promise<void>;
};

function Card({card,records,locale,active,registerGuard,onOpen}:Props&{card:typeof mobileHome.cards[number]}){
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
 const target=view?.targetViewKey;
 return <div ref={frame} data-rf-part="mobile-card" data-card-id={card.id} data-size={card.size}>
  {!target?<p role="status">{translate(locale,'workbench.theComponentIsUnavailable')}</p>
   :(visible||retained)&&<PluginPanel entry={{mount:'mobileBento',cardId:card.id,moduleKey,viewKey}} row={row} locale={locale}
    active visible={visible} editing={false} registerGuard={protect} size={card.size} openPrimary={()=>onOpen(moduleKey,target)}/>}
 </div>;
}

export function MobileBento(props:Props){
 const [foreground,setForeground]=useState(!document.hidden);
 useEffect(()=>{
  const refresh=()=>setForeground(!document.hidden);
  document.addEventListener('visibilitychange',refresh);
  return ()=>document.removeEventListener('visibilitychange',refresh);
 },[]);
 return <div data-rf-part="mobile-bento">
  {mobileHome.cards.map(card=><Card key={card.id} {...props} active={props.active&&foreground} card={card}/>)}
 </div>;
}
