import {View,Text,Scroll,windowSize,signal,effect,cleanup,lifecycle,type ViewRef,type ScrollRef} from "nsh";
import {Input} from "nsh/base";
import {Divider,Tool,inset} from "./MobileSettings";
import {PluginAppIcon} from "./PluginAppIcon";
import {Icon,ring,Button} from "./ShellControls";
import {SettingSwitch} from "./SettingsControls";
import {translate,type Language} from "./language";
import {appearanceTokens as theme} from "./native-appearance";
import {authorization,invoke,type Plugin} from "./workbench";
import {entries} from "./mobile-home";
import {searchBatch,restoreSearchFocus,exhausted,matchEntries,type SearchItem,type SearchRoute,type SearchGroup,type SearchSource} from "./mobile-search";

function Match(p:{label:string;term:string;small?:boolean}){
 const at=()=>p.term?p.label.toLowerCase().indexOf(p.term.toLowerCase()):-1;
 return <Text style={{color:p.small?theme()["text-secondary"]:theme().text,fontSize:p.small?12:14,numberOfLines:2,textOverflow:"ellipsis"}}>{at()<0?p.label:<>{p.label.slice(0,at())}<Text style={{color:theme().accent,fontWeight:600}}>{p.label.slice(at(),at()+p.term.length)}</Text>{p.label.slice(at()+p.term.length)}</>}</Text>;
}
export function MobileSearch(p:{locale:Language;records:Plugin[];favorites:string[];visible:boolean;back:()=>void;open:(route:string,result?:SearchRoute)=>void;extensions:()=>void;reload:()=>Promise<void>}){
 const t=(key:string)=>translate(p.locale,key);
 const input=signal(""),composing=signal(false),expanded=signal(false),failed=signal(false),busy=signal(false),focused=signal(false);
 const term=()=>input().trim();
 const matches=()=>{
  const all=entries(p.records).map(entry=>({...entry,labels:[entry.view.title.zh,entry.view.title.en,entry.row.key,...(entry.row.defaultViewKey===entry.view.key?[entry.row.name.zh,entry.row.name.en]:[])]}));
  return term()?matchEntries(all,term()):[...new Set([...p.favorites,...all.map(entry=>entry.route)])].flatMap(route=>all.find(entry=>entry.route===route)??[]).slice(0,5);
 };
 const sources=()=>p.records.filter(row=>row.installed&&row.enabled&&row.registered&&!row.issue&&row.available!==false).flatMap(row=>(row.searchSources??[]).filter(source=>source.state).map(source=>({
  pluginKey:row.key,sourceKey:source.key,state:source.state,enabled:source.enabled,optional:!source.defaultEnabled,body:source.fields.includes("body"),row,
  name:row.name[p.locale]+(row.searchSources!.length>1?" · "+source.key:"")
 }))).sort((a,b)=>Number(a.optional)-Number(b.optional)||Number(b.body)-Number(a.body));
 const key=(source:SearchSource)=>source.pluginKey+"/"+source.sourceKey;
 const identify=({pluginKey,sourceKey,state}:SearchSource)=>({pluginKey,sourceKey,state});
 const groups=signal<Record<string,SearchGroup>>({});
 let batch:ReturnType<typeof searchBatch>|undefined,field:ViewRef,scroll:ScrollRef,alive=true;
 let identity="",prior="",alternate="",currentSources:SearchSource[]=[];
 const nodes=new Map<string,ViewRef>();
 function remember(id:string){prior=id;alternate=id.split("#")[0];}
 function restore(){requestAnimationFrame(()=>{if(alive&&p.visible)restoreSearchFocus(prior,alternate,nodes,field);});}
 effect(()=>{
  const query=term(),paused=composing(),locale=p.locale;
  currentSources=sources().filter(source=>source.enabled).map(identify);
  const next=JSON.stringify([authorization(),currentSources,query,paused,locale]);
  if(next===identity)return;
  identity=next;
  batch?.close();batch=undefined;groups.set({});expanded.set(false);failed.set(false);
  scroll?.scrollTo({y:0,animated:false});nodes.clear();prior="";alternate="";
  if(query&&!paused)batch=searchBatch(currentSources,query,locale,(request,abort)=>invoke("platform.search.query",request,abort),(source,group)=>groups.set({...groups(),[key(source)]:group}));
 });
 effect(()=>{const visible=p.visible&&lifecycle()==="active";batch?.setPaused(!visible);if(visible)restore();});
 cleanup(()=>{alive=false;batch?.close();});
 async function request(action:()=>Promise<void>){
  if(busy()||composing())return;
  busy.set(true);failed.set(false);
  try{await action();}catch{if(alive)failed.set(true);}finally{if(alive)busy.set(false);}
 }
 function resolve(source:SearchSource,item:SearchItem){
  const original=batch;
  void request(async()=>{
   const result=await invoke<SearchRoute>("platform.search.resolve",{...identify(source),query:term(),locale:p.locale,entityId:item.id,version:item.version});
   if(alive&&original===batch)p.open(result.moduleKey+"/"+result.viewKey,result);
  });
 }
 function Heading(props:{text:string}){
  return <Text style={{fontSize:13,fontWeight:500,color:theme()["text-secondary"],lineHeight:18,marginTop:20,marginHorizontal:4,marginBottom:8}}>{props.text}</Text>;
 }
 const tile=()=>({backgroundColor:theme().surface,borderRadius:14,borderWidth:1,borderColor:theme()["border-soft"],overflow:"hidden" as const});
 const row=()=>({paddingHorizontal:16,minHeight:56,paddingVertical:8,gap:12});
 function More(props:{label:string;press:()=>void;inset:number}){
  return <View focusable focusVisibleStyle={ring()} role="button" accessibilityLabel={props.label} class="justify-center" style={{minHeight:56,paddingHorizontal:16}} onPress={props.press}>
   <Divider left={props.inset}/><Text style={{fontSize:14,color:theme()["text-secondary"]}}>{props.label}</Text>
  </View>;
 }
 return <View style={{flex:1,backgroundColor:theme().canvas}}>
 <View class="flex-row items-center" style={{paddingVertical:8,paddingLeft:8,paddingRight:16,borderBottomWidth:1,borderColor:theme()["border-soft"]}}>
 <Tool icon="reeflat-chevron-left" label={t("workbench.mobileBack")} disabled={busy()} press={p.back}/>
 <View class="flex-row items-center" style={{flex:1,height:48,paddingLeft:12,borderRadius:14,borderWidth:1,borderColor:focused()?theme().accent:"transparent",backgroundColor:theme().surface}}>
 <Icon name="reeflat-search" color={theme()["text-secondary"]} size={20}/>
 <Input ref={node=>field=node} accessibilityLabel={t("workbench.mobileSearch")} placeholder={t("workbench.mobileSearch")} value={input()} disabled={busy()} onFocus={()=>focused.set(true)} onBlur={()=>focused.set(false)} onChange={event=>input.set(event.value)} onCompositionChange={event=>composing.set(event.composing)} onSubmit={()=>{if(!composing())batch?.start();}} style={{flex:1,height:46,paddingHorizontal:8,placeholderColor:theme()["text-secondary"],fontSize:16,color:theme().text,backgroundColor:"transparent",borderWidth:0}}/>
 {!!input()&&<Tool icon="reeflat-close" label={t("search.clear")} press={()=>{input.set("");field.focus();}}/>}
 </View></View>
 <Scroll class="flex-1" ref={node=>scroll=node}><View style={{width:windowSize().width,paddingHorizontal:inset(),paddingBottom:16}}>
 {failed()&&<Heading text={t("search.unavailable")}/>}
 {matches().length>0&&<View><Heading text={t(term()?"search.entries":"search.common")}/>
 <View style={tile()}>{matches().slice(0,expanded()?undefined:5).map((entry,i)=>
 <View class="flex-row items-center" ref={node=>nodes.set(entry.route,node)} role="button" focusable focusVisibleStyle={ring()} accessibilityLabel={entry.view.title[p.locale]} onPress={()=>{remember(entry.route);p.open(entry.route);}} style={row()}>
 {i>0&&<Divider left={64}/>}<PluginAppIcon row={entry.row} size={36}/><View style={{flex:1}}><Match label={entry.view.title[p.locale]} term={term()}/></View><Icon name="reeflat-chevron-right"/>
 </View>)}
 {!expanded()&&matches().length>5&&<More inset={64} label={t("search.more")} press={()=>expanded.set(true)}/>}</View></View>}
 {sources().filter(source=>source.enabled).map(source=>{
  const id=key(source),group=()=>groups()[id];
  return <View>{group()&&!exhausted(group())&&<View><Heading text={source.name}/>
  <View style={tile()} ref={node=>nodes.set(id,node)} focusable>
  {group().items.slice(0,group().visible).map((item,i)=><View class="flex-row items-center" ref={node=>nodes.set(id+"#"+item.id,node)} role="button" focusable focusVisibleStyle={ring()} accessibilityLabel={item.title} onPress={()=>{remember(id+"#"+item.id);resolve(source,item);}} style={{...row(),minHeight:58}}>
  {i>0&&<Divider left={16}/>}<View style={{flex:1,gap:4}}><Match label={item.title} term={term()}/>
  {(item.snippet||source.body)&&<Match small label={(source.body?t(item.field==="body"?"search.body":"search.title")+" · ":"")+(item.snippet??"")} term={term()}/>}</View><Icon name="reeflat-chevron-right"/></View>)}
  {(group().loading||group().failed)&&<Heading text={t(group().loading?"search.loading":group().blocked?"search.unavailable":"search.failed")}/>}
  {!group().blocked&&!group().loading&&(group().failed||group().incomplete||group().cursor||group().items.length>group().visible)&&<More inset={16} label={t(group().incomplete?"search.continue":"search.more")} press={()=>{const current=currentSources.find(item=>key(item)===id);if(current)batch?.more(current);}}/>}
  </View></View>}</View>;
 })}
 {!matches().length&&sources().filter(s=>s.enabled).every(s=>!term()||exhausted(groups()[key(s)]))&&<Heading text={t(term()?"search.noMatches":"search.empty")}/>}
 {!entries(p.records).length&&<Button label={t("workbench.mobileExtensions")} press={p.extensions}/>}
 {!term()&&sources().some(s=>s.optional)&&<View><Heading text={t("search.sources")}/><View style={tile()}>
 {sources().filter(s=>s.optional).map((source,i)=><View class="flex-row items-center" style={{minHeight:48,paddingHorizontal:16,gap:12}}>
  {i>0&&<Divider left={16}/>}<Text style={{flex:1,fontSize:14,fontWeight:400,color:theme().text}}>{source.name}</Text>
  <SettingSwitch title={source.name} checked={source.enabled} disabled={busy()} change={enabled=>request(async()=>{await invoke("platform.search.enable",{...identify(source),enabled});await p.reload();})}/></View>)}
 </View></View>}
 </View></Scroll></View>;
}
