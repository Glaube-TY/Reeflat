import {translate} from '../../i18n/messages.mts';
import {useState} from 'react';
import {notify} from '../../../../sdk/plugin/ui.js';
type Action='notes'|'tasks'|'components';
const actions=['notes','tasks','components'] as const;
export default function Welcome({locale,gettingStarted}:{locale:'zh'|'en';gettingStarted?:(action:Action)=>Promise<void>}) {
 const [working,setWorking]=useState(false);
 const run=async(action:Action)=>{
  if(!gettingStarted||working)return;
  setWorking(true);
  try{await gettingStarted(action);}
  catch{notify(translate(locale,'welcome.unavailable'),{tone:'error',key:'welcome-action'});}
  finally{setWorking(false);}
 };
 return <div data-rf-part="welcome">
  <div data-rf-part="settings-actions">{actions.map(action=>
   <button key={action} type="button" disabled={!gettingStarted||working} onClick={()=>void run(action)}>{translate(locale,'welcome.'+action as `welcome.${Action}`)}</button>
  )}</div>
 </div>;
}
