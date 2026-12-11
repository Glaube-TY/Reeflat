import {translate} from '../../../packages/i18n/messages.mts';
import {useEffect,useRef,useState} from 'react';
import {newReeflatId} from '@reeflat/contracts';
import {DialogTrigger} from '../../../sdk/plugin/dialog-react';
import {Icon} from '../../../sdk/plugin/icons-react.js';
import {nativeInvoke,type PluginRow} from './native';
interface Field {key:string;kind:'text'|'number'|'toggle';label:{en:string;zh:string}}
interface Snapshot {revision:number;requestId:string|null;values:Record<string,string|number|boolean>}
interface Configuration {fields:Field[];snapshot:Snapshot}
interface Write {context:string;key:string;installationId:string;installationRevision:number;requestId:string;revision:number;values:Snapshot['values']}
export function PluginConfiguration({row,locale,disabled,available=true,onProtectionChange}:{row:PluginRow;locale:'zh'|'en';disabled:boolean;available?:boolean;onProtectionChange:(row:PluginRow,retained:boolean)=>void}){
 const [data,setData]=useState<Configuration>(),[values,setValues]=useState<Record<string,string|boolean>>({}),[busy,setBusy]=useState(false),[dirty,setDirty]=useState(false),[blocked,setBlocked]=useState(false),[error,setError]=useState(''),[checked,setChecked]=useState<Configuration>();
 const current=useRef(true),working=useRef(false),composing=useRef(false),fields=useRef<HTMLFormElement>(null),timer=useRef<ReturnType<typeof setTimeout>|undefined>(undefined);
 // shortcut: the original request stays in this renderer; M6 must retain it across process loss.
 const pending=useRef<Write|undefined>(undefined),zh=locale==='zh',id=row.context+'/'+row.installationId+'/'+row.revision;
 const target={context:row.context,key:row.key,installationId:row.installationId,installationRevision:row.revision};
 useEffect(()=>{current.current=true;return()=>{current.current=false;clearTimeout(timer.current);};},[]);
 useEffect(()=>onProtectionChange(row,dirty||blocked),[id,dirty,blocked,onProtectionChange]);
 const accept=(next:Configuration)=>{setData(next);setValues(Object.fromEntries(Object.entries(next.snapshot.values).map(([key,value])=>[key,typeof value==='boolean'?value:String(value)])));setDirty(false);setBlocked(false);setChecked(undefined);setError('');pending.current=undefined;};
 const matches=(snapshot:Snapshot,frame:Write)=>snapshot.requestId===frame.requestId&&snapshot.revision===frame.revision+1&&Object.keys(snapshot.values).length===Object.keys(frame.values).length&&Object.entries(frame.values).every(([key,value])=>snapshot.values[key]===value);
 const read=async()=>{
  if(working.current)return;working.current=true;setBusy(true);
  try{const next=await nativeInvoke<Configuration>('platform.plugins.configuration.read',target);if(current.current){if(!data||!dirty&&!blocked||pending.current&&matches(next.snapshot,pending.current))accept(next);else{setChecked(next);setError(translate(zh, "workbench.stateCheckedYourInputIsKept"));}}}
  catch{if(current.current)setError(translate(zh, "workbench.cannotReadSettingsYourInputIsKept"));}
  finally{working.current=false;if(current.current)setBusy(false);}
 };
 const write=async(frame:Write)=>{
  if(working.current)return;working.current=true;setBusy(true);setError('');pending.current=frame;
  try{const next=await nativeInvoke<Snapshot>('platform.plugins.configuration.write',frame);if(!matches(next,frame))throw Error('Unconfirmed settings receipt');if(current.current&&data)accept({...data,snapshot:next});}
  catch{if(current.current){setBlocked(true);setChecked(undefined);setError(translate(zh, "workbench.saveUnconfirmedTheOriginalRequestAndInputAre"));}}
  finally{working.current=false;if(current.current)setBusy(false);}
 };
 const save=async()=>{
  clearTimeout(timer.current);if(!data||!dirty||blocked||working.current||composing.current||!available||!fields.current?.checkValidity())return;
  const typed:Snapshot['values']={};for(const field of data.fields){const value=values[field.key];if(field.kind==='number'){const number=typeof value==='string'&&value.trim()!==''?Number(value):NaN;if(!Number.isFinite(number)||Math.abs(number)>1e12)return;typed[field.key]=number;}else typed[field.key]=value;}
  await write({...target,requestId:newReeflatId(),revision:data.snapshot.revision,values:typed});
 };
 const latestSave=useRef(save);latestSave.current=save;
 useEffect(()=>{if(dirty&&!blocked&&!composing.current)timer.current=setTimeout(()=>void latestSave.current(),350);return()=>clearTimeout(timer.current);},[values]);
 const change=(key:string,value:string|boolean)=>{setValues(old=>({...old,[key]:value}));setDirty(true);setError('');setChecked(undefined);};
 const title=(translate(zh, "workbench.settings2"))+row.name[locale];
 return <div data-rf-part="extension-configuration"><DialogTrigger label={title} disabled={disabled} variant="ghost" size="icon" onActivate={()=>{if(!data)void read();}} options={{width:560,beforeClose:async()=>{await latestSave.current();}}} content={<section data-rf-part="settings-editor" data-rf-settings-editor aria-label={title}>
  <h3>{row.name[locale]}</h3>
  {!available&&<p role="alert">{translate(zh, "workbench.thePluginHasChangedYourSettingsInputIs")}</p>}
  {busy&&<p role="status">{translate(zh, "workbench.working")}</p>}{error&&<p role="alert">{error}</p>}
  {data&&<form ref={fields} onCompositionStart={()=>{composing.current=true;clearTimeout(timer.current);}} onCompositionEnd={()=>{composing.current=false;clearTimeout(timer.current);timer.current=setTimeout(()=>void latestSave.current(),350);}} onBlur={event=>{if(!event.currentTarget.contains(event.relatedTarget))void save();}} onSubmit={event=>{event.preventDefault();void save();}}><fieldset disabled={busy||blocked||!available}>{data.fields.map(field=><label data-rf-part={field.kind==='toggle'?'setting-toggle':'setting-row'} key={field.key}><span>{field.label[locale]}</span>{field.kind==='toggle'?<input type="checkbox" role="switch" checked={values[field.key]===true} onChange={event=>change(field.key,event.target.checked)}/>:<input type={field.kind==='number'?'number':'text'} value={String(values[field.key]??'')} maxLength={field.kind==='text'?512:undefined} min={field.kind==='number'?-1e12:undefined} max={field.kind==='number'?1e12:undefined} step={field.kind==='number'?'any':undefined} required={field.kind==='number'} onChange={event=>change(field.key,event.target.value)}/>}</label>)}</fieldset></form>}
  {(!data||blocked||error)&&<div data-rf-part="settings-actions"><button type="button" disabled={busy} onClick={()=>void read()}>{translate(zh, "workbench.checkSettingsState")}</button>{pending.current&&checked?.snapshot.revision===pending.current.revision&&<button type="button" disabled={busy||!available} onClick={()=>void write(pending.current!)}>{translate(zh, "workbench.continueOriginalSettingsRequest")}</button>}{checked&&<button type="button" data-rf-variant="text" disabled={busy} onClick={()=>accept(checked)}>{translate(zh, "workbench.useSavedSettings")}</button>}</div>}
 </section>}><Icon name="reeflat-settings"/></DialogTrigger>{(dirty||blocked)&&<p data-rf-part="settings-retained" role={blocked?'alert':'status'}>{blocked?(translate(zh, "workbench.settingsUnconfirmed")):(translate(zh, "workbench.settingsInputKept"))}</p>}</div>;
}
