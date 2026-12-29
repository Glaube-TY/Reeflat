import {Text,View,cleanup,computed,effect,signal,untracked} from "nsh";
import type {JSX} from "nsh/jsx-runtime";
import {Button} from "../../../apps/ui/ShellControls";
import {StreamList,streamWindow} from "../../../apps/ui/StreamList";
import {appearanceTokens as theme} from "../../../apps/ui/native-appearance";
import {coldIndicator} from "../../../apps/ui/shared-controls";
import type {ViewSession} from "../../../apps/ui/view-host";
import type {Language} from "../../../apps/ui/language";
import {translate} from "../i18n/messages.mts";
import {identity,ordered,period,readPage,type RecordItem,type Source} from "./calendar";

function lane(source:Source){
 return {source,window:streamWindow<RecordItem>(identity)};
}
type Lane=ReturnType<typeof lane>;

export function Agenda(p:{
 day:Date;sources:Source[];locale:Language;active:boolean;touch:boolean;call:ViewSession["operation"];
 render:(row:RecordItem)=>JSX.Element;
}){
 const lanes=signal<Lane[]>([]);
 const t=(key:string)=>translate(p.locale,"calendar."+key);
 function start({source,window}:Lane){
  const range=period("day",p.day),locale=p.locale;
  return window.start(async({cursor,signal})=>{
   const page=await readPage(p.call,source.key,range,locale,()=>!signal.aborted&&p.active,cursor);
   return {nextCursor:page.nextCursor,previousCursor:page.previousCursor,items:page.items.map(row=>({...row,source:source.key,sourceName:source.name[locale]})).sort(ordered)};
  });
 }
 effect(()=>{
  const sources=p.sources;
  p.locale;
  if(!p.active)return;
  const next=sources.map(lane);
  lanes.set(next);
  untracked(()=>next.forEach(reader=>void start(reader)));
  cleanup(()=>next.forEach(reader=>reader.window.cancel()));
 });
 const errors=computed(()=>lanes().filter(reader=>reader.window.error()));
 const waiting=()=>lanes().some(reader=>reader.window.busy());
 const cold=coldIndicator(waiting);
 const edges=computed(()=>{
  let front:Lane|undefined,back:Lane|undefined;
  for(const reader of lanes()){
   const window=reader.window,rows=window.rows();
   if(window.error()||!rows.length)continue;
   if(window.more()&&(!front||ordered(rows.at(-1)!,front.window.rows().at(-1)!)<0))front=reader;
   if(window.back()&&(!back||ordered(rows[0]!,back.window.rows()[0]!)>0))back=reader;
  }
  return {front,back};
 });
 const rows=computed(()=>{
  const lower=edges().back?.window.rows()[0],upper=edges().front?.window.rows().at(-1);
  return lanes().flatMap(reader=>reader.window.error()?[]:reader.window.rows()).filter(row=>(!lower||ordered(row,lower)>=0)&&(!upper||ordered(row,upper)<=0)).sort(ordered);
 });
 const more=()=>edges().front??lanes().find(reader=>reader.window.more()&&!reader.window.error());
 const next=()=>more()?.window.next();
 const previous=()=>edges().back?.window.previous();
 const footer=()=> <View>
  {cold()&&<Text role="status" style={{fontSize:12.13,color:theme()["text-muted"]}}>{t("loading")}</Text>}
  {!waiting()&&!rows().length&&!errors().length&&!more()&&<Text role="status" style={{fontSize:12.13,color:theme()["text-muted"]}}>{t("noItems")}</Text>}
  {!!more()&&<Button variant="text" label={t("next")} height={p.touch?48:32} disabled={more()?.window.busy()} press={next}/>}
 </View>;
 return <>
  {errors().map(reader=><View class="flex-row items-center">
   <Text style={{flex:1,fontSize:12.13,color:theme()["text-secondary"]}}>{t("unableToRead")+reader.source.name[p.locale]}</Text>
   <Button variant="text" label={t("retry")} height={p.touch?48:32} press={()=>start(reader)}/>
  </View>)}
  <StreamList rows={rows()} identify={identity} enabled={p.active} estimatedItemSize={p.touch?52:42}
    onEnd={next} onStart={previous} footer={footer} render={row=><View class="flex-row items-center" style={{gap:6}}>
     <Text style={{fontSize:12.13,maxWidth:"24%",numberOfLines:1,textOverflow:"ellipsis",color:theme()["text-muted"]}}>{row.sourceName}</Text>
     <View class="flex-1">{p.render(row)}</View>
    </View>}/>
 </>;
}
