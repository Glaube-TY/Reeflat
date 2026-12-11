import {translate} from '../../../packages/i18n/messages.mts';
import {lazy,Suspense,useEffect,useRef,useState,type ReactNode} from 'react';
import {browserHost} from './browser-host';
import {BrowserAccess} from './BrowserAccess';
import {StartupScreen} from './StartupScreen';
import type {DataSpaceState,Reply} from './native';
import {useLanguage} from './language';
import {tauriCall,tauriHost} from './tauri-host';
const DataSpacePicker=lazy(()=>import('./DataSpacePicker'));
export function Startup({initialSpace,children}:{initialSpace?:Promise<Reply<DataSpaceState>|undefined>;children:(space?:DataSpaceState)=>ReactNode}){
 const [space,setSpace]=useState<DataSpaceState>(),[failed,setFailed]=useState(false);
 const request=useRef(0);
 const check=async(pending?:typeof initialSpace)=>{const id=++request.current;setFailed(false);try{const reply=await(pending??window.reeflat!.dataSpaces!.state());if(!reply?.ok||!reply.result)throw Error('unavailable');if(id===request.current)setSpace(reply.result);}catch{if(id===request.current)setFailed(true);}};
 useEffect(()=>{const spaces=window.reeflat?.dataSpaces;if(!spaces)return;const off=spaces.onChange?.(()=>void check());void check(initialSpace);return()=>{request.current++;off?.();};},[initialSpace]);
 useEffect(()=>{if(tauriHost)void tauriCall('lifecycle.ready');},[]);
 const locale=useLanguage();
 if(window.reeflat?.dataSpaces&&(!space||space.opening))return <StartupScreen busy={!failed}>{failed?<><p role="alert">{translate(locale, "workbench.cannotReadWorkspaces")}</p><button type="button" data-rf-variant="text" onClick={()=>void check()}>{translate(locale, "workbench.retry")}</button></>:<p role="status">{space?.opening==='root'?(translate(locale, "workbench.openingDataSpace")):space?.opening==='index'?(translate(locale, "workbench.readingDataSpaces")):(translate(locale, "workbench.opening2"))}</p>}</StartupScreen>;
 if(window.reeflat?.dataSpaces&&space&&!space.current)return <Suspense fallback={<StartupScreen><p role="status">{translate(locale, "workbench.opening2")}</p></StartupScreen>}><DataSpacePicker state={space} onOpened={check} onReload={check}/></Suspense>;
 return browserHost?<BrowserAccess>{children(space)}</BrowserAccess>:children(space);
}
