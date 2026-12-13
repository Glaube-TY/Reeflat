import {translate} from '../../../packages/i18n/messages.mts';
import {lazy,Suspense,useState,type RefObject} from 'react';
import {DialogTrigger,type DialogControl} from '../../../sdk/plugin/dialog-react';
import {Icon} from '../../../sdk/plugin/icons-react';
import type {AssistantReference} from '../../../sdk/plugin/assistant-react';
import './agent.css';

const AssistantChat=lazy(async()=>({default:(await import('../../../plugins/assistant/src/Chat')).AssistantChat}));

export function AgentDrawer({locale,control,attachment,count,hidden,disabled}:{locale:'zh'|'en';control:RefObject<DialogControl|null>;attachment?:{serial:number;reference:AssistantReference};count:number;hidden?:boolean;disabled?:boolean}){
 const [activated,setActivated]=useState(false);
 const zh=locale==='zh',label=translate(zh, "workbench.aiAssistant");
 return <span className="agent-drawer-trigger" hidden={hidden}><DialogTrigger label={label} disabled={disabled} toggleOnClick variant="ghost" size="icon" control={control} options={{presentation:'drawer',width:420,initialFocus:'textarea'}} onActivate={()=>setActivated(true)} content={activated?<Suspense fallback={<p role="status">{translate(zh, "workbench.openingAssistant")}</p>}><AssistantChat locale={locale} attachment={attachment} drawer/></Suspense>:null}>
  <Icon name="reeflat-assistant"/>{count>0&&<span className="agent-badge" aria-label={translate(zh, "workbench.pending", [count])}>{Math.min(count,99)}</span>}
 </DialogTrigger></span>;
}
