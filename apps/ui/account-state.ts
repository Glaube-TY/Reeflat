import {cleanup,effect,untracked} from "nsh";
import {syncNotice,type SyncNotice} from "./workbench";
import type {Page} from "./SettingsControls";

export interface AccountState {signedIn:boolean;suggestedName?:string;supported:boolean;portal?:string;redemptionAvailable?:boolean;entitlements:string[];account?:{accountId:string;emailLabel:string;membershipState?:string;expiresAt?:string}}
export function eligible(account:AccountState|null){
 const state=account?.account;
 return !!account?.signedIn&&account.entitlements.includes("selfHostedMultiDevice")&&state?.membershipState!=="term_expired"&&(!state?.expiresAt||Date.parse(state.expiresAt)>Date.now());
}
export function settingsReads(visible:()=>boolean,owner:()=>string|undefined,revision:()=>SyncNotice|undefined){
 let sequence=0,dirty=true,pending=false;
 function invalidate(force=true){sequence++;dirty=force||dirty||pending;pending=false;}
 function begin(){
  if(!visible()){invalidate();return;}
  const ticket=++sequence,stamp=revision();
  let account=owner();
  dirty=false;pending=true;
  return {
   current:()=>ticket===sequence&&visible()&&revision()===stamp&&owner()===account,
   adopted:()=>{account=owner();},
   finish:()=>{if(ticket===sequence)pending=false;}
  };
 }
 return {begin,invalidate,ready:()=>visible()&&dirty};
}
export function watchSettings(scope:Page["scope"],tab:string,owner:()=>string|undefined,blocked:()=>boolean,read:()=>Promise<void>,changed?:(next:SyncNotice)=>void,retainRead=false){
 const context=scope.current().context,revision=()=>syncNotice(context);
 let alive=true,access=0,previous=untracked(revision);
 const visible=()=>alive&&scope.current().context===context&&scope.active()===tab;
 const reads=settingsReads(()=>visible()||retainRead&&alive&&scope.current().context===context,owner,revision);
 effect(()=>{
  const stamp=revision(),show=visible(),hold=blocked();
  if(stamp!==previous){
   previous=stamp;reads.invalidate();
   if(stamp?.blocked||stamp?.revoked)access++;
   if(stamp)untracked(()=>changed?.(stamp));
  }
  if(!show||hold){if(!retainRead||hold)reads.invalidate(false);}
  else if(reads.ready())void Promise.resolve().then(()=>{if(visible()&&reads.ready()&&!blocked())return read();});
 });
 cleanup(()=>{alive=false;reads.invalidate();});
 function operation(){
  const token=access,account=owner();
  return ()=>visible()&&access===token&&owner()===account;
 }
 return {...reads,visible,operation};
}
