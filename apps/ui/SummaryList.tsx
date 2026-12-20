import type {JSX} from "nsh/jsx-runtime";
import {View,Text,Scroll,signal,effect,cleanup,type ViewRef} from "nsh";
import {Button,contextMenu,ring,run,type Item} from "./ShellControls";
import {summaryList,type SummaryItem,type SummaryPage} from "./shared-controls";
import {appearanceTokens as theme} from "./native-appearance";
import {translate,type Language} from "./language";

export function SummaryList(p:{title:string;locale:Language;empty:string;visible:boolean;version:string;mobile:boolean;
 load:(abort:AbortSignal)=>Promise<SummaryPage>;onOpen:(id:string)=>Promise<void>;openPrimary?:()=>void;
 menu?:()=>Item[];renderPreview?:(row:SummaryItem)=>JSX.Element;controls?:()=>JSX.Element}){
 const state=signal(0),preview=signal<SummaryItem|undefined>(undefined);
 let revision=0,controller:AbortController|undefined,menu:ViewRef,hover:ReturnType<typeof setTimeout>;
 const list=summaryList(()=>state.set(++revision));
 const page=()=>{state();return list.state();};
 function reload(){
  controller?.abort();controller=new AbortController();
  const abort=controller.signal;
  leave();
  void list.refresh(p.version,p.visible,()=>p.load(abort));
 }
 function leave(){clearTimeout(hover);preview.set(undefined);}
 function enter(row:SummaryItem){
  if(p.mobile||!p.renderPreview)return;
  clearTimeout(hover);
  hover=setTimeout(()=>preview.set(row),160);
 }
 effect(reload);
 cleanup(()=>{controller?.abort();clearTimeout(hover);list.dispose();});
 async function options(){
  const bounds=await menu.measure();
  if(bounds&&p.menu)contextMenu("button",{x:bounds.pagePosition.x,y:bounds.pagePosition.y+bounds.bounds.size.height},p.menu(),[],p.locale,menu);
 }
 return <View class="flex-1" onMouseLeave={leave}>
  <View class="flex-row items-center" style={{minHeight:p.mobile?44:36}}>
   <Text onPress={p.openPrimary} style={{flex:1,color:theme().text,fontWeight:600,numberOfLines:1,textOverflow:"ellipsis"}}>{p.title}</Text>
   {p.controls?.()}
   {p.menu&&<Button label={p.locale==="zh"?"更多":"More"} icon="reeflat-more" variant="icon" bind={node=>menu=node} press={options}/>}
  </View>
  <Scroll class="flex-1">
   {page().rows.map(row=><View role="button" focusable focusVisibleStyle={ring()} accessibilityLabel={row.title}
    onMouseEnter={()=>enter(row)} onMouseLeave={leave} onPress={()=>run(()=>p.onOpen(row.id))} hoverStyle={{backgroundColor:theme()["surface-hover"]}}
    class="flex-row items-center" style={{minHeight:p.mobile?44:32,gap:8}}>
    <Text style={{flex:1,color:theme().text,fontSize:14,numberOfLines:1,textOverflow:"ellipsis"}}>{row.title}</Text>
    {row.detail&&<Text style={{color:row.due==="overdue"?theme().danger:theme()["text-secondary"],fontSize:12}}>{row.detail}</Text>}
   </View>)}
   {page().phase==="ready"&&!page().rows.length&&<Text role="status" style={{color:theme()["text-secondary"]}}>{p.empty}</Text>}
   {page().phase==="failed"?<Button variant="text" label={translate(p.locale,"sdk.retry")} press={()=>page().more?list.more():reload()}/>:
    page().more&&<Button variant="text" disabled={page().paging} label={p.locale==="zh"?"加载更多":"Load more"} press={list.more}/>}
  </Scroll>
  {preview()&&p.renderPreview?.(preview()!)}
 </View>;
}
