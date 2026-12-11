import {useCallback,useEffect,useRef,useState,type RefObject} from 'react';
import {DialogTrigger,type DialogControl} from '../../../sdk/plugin/dialog-react';
import type {AssistantBridge,AssistantReference} from '../../../sdk/plugin/assistant-react';
import {translate} from '../i18n/messages.mts';
import type {ChatAttachment} from './chat-attachments';
import type {AgentLocale,ModelSelection} from './types';

export const compactCommand='/compact';

export type ContextMarker={
 id:string;before:number;coveredTurns:number;tokensBefore:number;tokensAfter:number;summary:string;references?:AssistantReference[];
};
export type ContextUsage={
 revision?:number;contextWindow:number;inputWindow:number;usedTokens:number;systemTokens:number;toolTokens:number;historyTokens:number;recentTokens:number;summaryTokens:number;percent:number;calibrated?:boolean;canCompact:boolean;markers?:ContextMarker[];
};
type ContextInput={id?:string;selection:ModelSelection;text?:string;references?:AssistantReference[];attachments?:ChatAttachment[]};
type ContextResult={scope:string;id?:string;usage?:ContextUsage;markers?:ContextMarker[];failed?:boolean};

function contextScope(id:string|undefined,selection:ModelSelection){
 return JSON.stringify([id,selection.providerId,selection.modelId,selection.reasoningEffort??'']);
}

export function useContextUsage(request:AssistantBridge['request']|undefined,active:boolean,input:ContextInput|undefined,revision:number|undefined){
 const scope=input?contextScope(input.id,input.selection):'';
 const activeScope=useRef(scope),previousScope=useRef(''),sequence=useRef(0);
 activeScope.current=scope;
 const [result,setResult]=useState<ContextResult>();
 const adoptUsage=useCallback((id:string|undefined,selection:ModelSelection,usage:ContextUsage)=>{
  const responseScope=contextScope(id,selection);
  if(activeScope.current!==responseScope)return;
  sequence.current++;
  setResult({scope:responseScope,id,usage,markers:usage.markers});
 },[]);
 const refresh=useCallback(async()=>{
  if(!request||!input)return;
  const current=++sequence.current;
  try{
   const usage=await request<ContextUsage>('context.read',input);
   if(sequence.current===current&&activeScope.current===scope)adoptUsage(input.id,input.selection,usage);
  }catch{
   if(sequence.current===current&&activeScope.current===scope)setResult(previous=>({scope,id:input.id,usage:previous?.scope===scope?previous.usage:undefined,markers:previous?.id===input.id?previous?.markers:undefined,failed:true}));
  }
 },[request,input,scope,adoptUsage]);
 useEffect(()=>{
  if(!request||!active||!input)return;
  const delay=previousScope.current===scope?200:0;
  previousScope.current=scope;
  const timer=window.setTimeout(()=>void refresh(),delay);
  return()=>window.clearTimeout(timer);
 },[active,input,request,scope,revision,refresh]);
 return {usage:result?.scope===scope?result.usage:undefined,markers:result?.id===input?.id?result?.markers:undefined,failed:result?.scope===scope&&!!result.failed,adoptUsage,refresh};
}

export function contextTokenCount(value:number,locale:AgentLocale,compact=false){
 const formatter=new Intl.NumberFormat(locale==='zh'?'zh-CN':'en-US',{maximumFractionDigits:1});
 return compact&&value>=1000?formatter.format(value/1000)+'k':formatter.format(value);
}

export function ContextMeter({locale,usage,failed,compacting,compactionError,unconfirmed,disabled,actionDisabled,control,refresh,compact,check,retryCompaction}:{
 locale:AgentLocale;usage?:ContextUsage;failed:boolean;compacting:boolean;compactionError?:string;unconfirmed:boolean;disabled:boolean;actionDisabled:boolean;
 control:RefObject<DialogControl|null>;refresh:()=>void;compact:()=>void;check:()=>void;retryCompaction:()=>void;
}){
 const zh=locale==='zh',percent=usage?Math.max(0,Math.round(usage.percent)):0;
 const warning=(usage?.percent??0)>=80;
 const label=usage?translate(zh,'assistant.contextMeterValue',[contextTokenCount(usage.usedTokens,locale,true),contextTokenCount(usage.inputWindow,locale,true),percent]):translate(zh,'assistant.contextMeter');
 const rows=usage?[
  {label:translate(zh,'assistant.contextSystem'),tokens:usage.systemTokens},
  {label:translate(zh,'assistant.contextTools'),tokens:usage.toolTokens},
  {label:translate(zh,'assistant.contextOlderHistory'),tokens:usage.historyTokens},
  {label:translate(zh,'assistant.contextRecentHistory'),tokens:usage.recentTokens},
  {label:translate(zh,'assistant.contextSummary'),tokens:usage.summaryTokens},
 ].filter(row=>row.tokens>0):[];
 if(usage?.calibrated){
  const adjustment=usage.usedTokens-rows.reduce((total,row)=>total+row.tokens,0);
  if(adjustment)rows.push({label:translate(zh,'assistant.contextCalibrationAdjustment'),tokens:adjustment});
 }
 return <div className="assistant-context-meter" data-context-warning={warning||undefined} data-context-busy={compacting||undefined}>
  <DialogTrigger label={label} variant="ghost" size="icon" trigger="hover" control={control} disabled={disabled} onActivate={refresh} options={{width:292,position:'anchor',initialFocus:'[data-assistant-context-action]'}} content={()=> <section className="assistant-context-popover" aria-label={translate(zh,'assistant.contextMeter')}>
   <strong>{translate(zh,'assistant.contextMeter')}</strong>
   {usage&&<>
    <p className="assistant-context-total" data-context-warning={warning||undefined}>{label}</p>
    <small>{translate(zh,usage.calibrated?'assistant.contextCalibrated':'assistant.contextEstimated')}</small>
    <dl>{rows.map(row=><div key={row.label}><dt>{row.label}</dt><dd>{translate(zh,'assistant.contextUsageRowValue',[contextTokenCount(row.tokens,locale),Math.round(row.tokens/Math.max(1,usage.usedTokens)*100)])}</dd></div>)}</dl>
   </>}
   {!usage&&!failed&&<p role="status">{translate(zh,'assistant.contextMeasuring')}</p>}
   {usage&&!usage.canCompact&&!unconfirmed&&!compacting&&<small>{translate(zh,'assistant.contextNothingToCompact')}</small>}
   {failed&&<p role="alert">{translate(zh,'assistant.contextReadFailed')}</p>}
   {compactionError&&<p role="alert">{compactionError}</p>}
   <div className="assistant-context-actions">
    {failed&&<button type="button" data-rf-variant="text" onClick={refresh}>{translate(zh,'assistant.contextRetry')}</button>}
    {unconfirmed?<>
     <button type="button" data-rf-variant="text" data-assistant-context-action disabled={compacting||actionDisabled} onClick={check}>{translate(zh,'assistant.checkStatus')}</button>
     <button type="button" data-rf-variant="ghost" disabled={compacting||actionDisabled} onClick={retryCompaction}>{translate(zh,'assistant.contextRetryCompaction')}</button>
    </>:
     <button type="button" data-rf-variant="ghost" data-assistant-context-action disabled={compacting||actionDisabled||failed||!usage?.canCompact} onClick={compact}>{translate(zh,compacting?'assistant.contextCompacting':'assistant.contextCompactNow')}</button>
    }
   </div>
  </section>}>
   <svg aria-hidden="true" focusable="false" width="16" height="16" viewBox="0 0 18 18" fill="none">
    <circle className="assistant-context-ring-track" cx="9" cy="9" r="6.5" stroke="currentColor" strokeWidth="2"/>
    {percent>0&&<circle className="assistant-context-ring-value" cx="9" cy="9" r="6.5" pathLength="100" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeDasharray={Math.min(100,percent)+' 100'} transform="rotate(-90 9 9)"/>}
   </svg>
  </DialogTrigger>
 </div>;
}
