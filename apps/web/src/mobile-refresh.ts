import {createContext} from 'react';
import type {SummaryRead} from '../../../packages/ui/src/summary-react';
import type {HomeLayout} from './mobile-home';
import type {PluginRow} from './native';

type RefreshInputs={
 layout?:HomeLayout;records:PluginRow[];catalogFailed:boolean;
 refreshSnapshot:(signal:AbortSignal)=>Promise<{layout:HomeLayout;deferred:boolean}|undefined>;
 refresh:()=>Promise<void>;
};
export type HomeReport={deferred:boolean;updated:number;failed:number;skipped:number;incomplete:boolean};
type Reader=(signal:AbortSignal)=>Promise<void>;

export class HomeRefresh {
 cards=new Map<string,SummaryRead>();
 sync?:Reader;
 notifications?:Reader;
 private current?:{controller:AbortController;result:Promise<HomeReport>};
 get busy(){return !!this.current;}
 cancel(){
  this.current?.controller.abort();
  this.current=undefined;
 }
 start(inputs:RefreshInputs){
  if(this.current)return this.current.result;
  const controller=new AbortController();
  const result=this.read(inputs,controller.signal).finally(()=>{
   if(this.current?.controller===controller)this.current=undefined;
  });
  this.current={controller,result};
  return result;
 }
 private async read({layout,records,catalogFailed,refreshSnapshot,refresh}:RefreshInputs,signal:AbortSignal){
  const report:HomeReport={deferred:false,updated:0,failed:0,skipped:0,incomplete:false};
  const next=await refreshSnapshot(signal).catch(()=>undefined);
  signal.throwIfAborted();
  if(!next)report.incomplete=true;
  report.deferred=!!next?.deferred;
  const home=next?.layout??layout;
  const routes=home?[...home.icons,...home.tabs,...home.cards.map(card=>card.view)]:[];
  if(catalogFailed||routes.some(route=>{
   const [moduleKey,viewKey]=route.split('/');
   return !records.some(row=>row.key===moduleKey&&row.views.some(view=>view.key===viewKey));
  })){
   await refresh().catch(()=>{report.incomplete=true;});
  }
  signal.throwIfAborted();
  if(layout!==home)await new Promise<void>(resolve=>requestAnimationFrame(()=>resolve()));
  signal.throwIfAborted();
  const retained=home?.cards.filter(card=>layout?.cards.some(old=>old.id===card.id&&old.view===card.view))??[];
  const worker=async()=>{
   while(retained.length){
    signal.throwIfAborted();
    const card=retained.shift()!;
    const read=this.cards.get(card.id);
    const outcome=read?await read(signal).catch(()=>'failed'):'deferred';
    if(outcome==='updated')report.updated++;
    else if(outcome==='failed')report.failed++;
    else report.skipped++;
   }
  };
  await Promise.all([worker(),worker()]);
  signal.throwIfAborted();
  const checks=await Promise.allSettled([this.sync,this.notifications].map(async check=>{
   if(!check)throw Error('unavailable');
   await check(signal);
  }));
  signal.throwIfAborted();
  if(checks.some(check=>check.status==='rejected'))report.incomplete=true;
  return report;
 }
}
export const MobileRefresh=createContext<HomeRefresh|null>(null);
