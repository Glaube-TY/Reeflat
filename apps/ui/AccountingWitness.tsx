import {mount,signal,View,Text} from "nsh";
import {AccountingView} from "../../plugins/accounting/src/views/main";
import type {ViewSession,Surface} from "./view-host";

mount(()=>{
 const surface=signal({mount:"desktop",trustedBuiltin:true,readOnly:false,contentRevision:1} as Surface),scans=signal(0);
 const session={bind(){},projection:()=>({peek:()=>undefined,save(){}}),async operation(key:string){
  if(key==="pending"){
   await Promise.resolve();
   scans.set(scans()+1);
   if(scans()<5)surface.set({...surface(),contentRevision:surface().contentRevision+1});
   return [];
  }
  const amountMinor=surface().contentRevision*100;
  return {items:key==="entries"?[{day:"2026-12-01",currency:"CNY",kind:"expense",category:"餐饮",amountMinor}]:[],nextCursor:null};
 }} as unknown as ViewSession;
 return <View class="flex-1">
  <View testID="refresh" role="button" onPress={()=>surface.set({...surface(),contentRevision:surface().contentRevision+1})}><Text>{"scans="+scans()}</Text></View>
  <AccountingView session={session} surface={surface} components={()=>{}} available={surface().trustedBuiltin} readOnly={surface().readOnly}
   locale="zh" contentRevision={surface().contentRevision}/>
 </View>;
});
