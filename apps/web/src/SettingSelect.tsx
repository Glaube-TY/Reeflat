import {useRef} from 'react';
import {DialogTrigger,type DialogControl} from '../../../sdk/plugin/dialog-react';
import {Icon} from '../../../sdk/plugin/icons-react';
import {mobilePressFeedback} from '../../../sdk/plugin/page-react';
import {mobileShell} from './mobile';

type Option<Value extends string>={value:Value;label:string;disabled?:boolean};

export function SettingSelect<Value extends string>({id,label,value,options,disabled,onChange}:{
 id:string;label:string;value:Value;options:readonly Option<Value>[];disabled?:boolean;onChange:(value:Value)=>void;
}){
 const picker=useRef<DialogControl>(null);
 if(!mobileShell)return <div data-rf-part="setting-row">
  <label htmlFor={id}>{label}</label>
  <select id={id} value={value} disabled={disabled} onChange={event=>{
   const option=options.find(option=>option.value===event.currentTarget.value);
   if(option&&!option.disabled)onChange(option.value);
  }}>{options.map(option=><option key={option.value} value={option.value} disabled={option.disabled}>{option.label}</option>)}</select>
 </div>;

 const current=options.find(option=>option.value===value)?.label;
 return <div data-rf-part="mobile-setting-choice">
  <DialogTrigger label={current?label+' · '+current:label} variant="ghost" disabled={disabled} control={picker}
   options={{position:'bottom',initialFocus:'[aria-current=true]:not(:disabled)'}}
   content={<div data-rf-part="mobile-setting-options">
    <h2>{label}</h2>
    <ul {...mobilePressFeedback} data-rf-ui="mobile-settings-group" aria-label={label}>
     {options.map(option=><li key={option.value}>
      <button type="button" data-rf-variant="ghost" aria-current={option.value===value||undefined} disabled={disabled||option.disabled} onClick={()=>{
       if(option.value!==value)onChange(option.value);
       picker.current?.close();
      }}><span data-rf-part="setting-label">{option.label}</span>{option.value===value&&<Icon name="reeflat-check"/>}</button>
     </li>)}
    </ul>
   </div>}>
   <span data-rf-part="setting-label">{label}</span>
   <span data-rf-part="setting-value">{current}</span>
   <Icon name="reeflat-chevron-right"/>
  </DialogTrigger>
 </div>;
}
