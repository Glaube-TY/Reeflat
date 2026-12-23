import {View,Text,Scroll,signal,cleanup,PanResponder,windowSize,type ScrollRef,type ViewRef} from "nsh";
import {translate,type Language} from "./language";
import {appearanceTokens as theme} from "./native-appearance";
import {Icon,Button,confirmAction,ring,run} from "./ShellControls";
import {Input} from "nsh/base";
import {Label} from "./SettingsControls";
import {Divider,Header,Tool,inset,type Sheet} from "./MobileSettings";
import {discardChanges} from "./SettingsWindow";
import {allocate,type Plugin} from "./workbench";
import {entries,homeSizeError,createHome,readHome,saveHome,type Entry,type HomeSnapshot,type HomeLayout,type HomeCard} from "./mobile-home";

const sections=["icons","cards","tabs"] as const;
const bounds=(view:string,key:string)=>view==="notes/topic"?({folder:507,tag:64,keyword:160} as Record<string,number>)[key]:undefined;
function Segments(p:{options:readonly string[];selected:number;change:(index:number)=>void;disabled?:boolean;wide?:boolean}){
 return <View class="flex-row" style={{gap:4}}>
 {p.options.map((text,index)=><View role="button" focusable focusVisibleStyle={ring()} accessibilityLabel={text} accessibilityState={{selected:index===p.selected}} disabled={p.disabled} class="items-center justify-center" style={{height:48,borderRadius:7,flex:p.wide?1:undefined,minWidth:p.wide?0:72,backgroundColor:index===p.selected?theme()["accent-soft"]:"transparent"}} onPress={()=>p.change(index)}>
 <Text style={{fontSize:p.wide?14:13,color:index===p.selected?theme().accent:theme()["text-secondary"]}}>{text}</Text></View>)}
 </View>;
}
function reorder<T>(rows:T[],from:number,to:number){
 const next=[...rows],removed=next.splice(from,1);
 if(to>=0)next.splice(to,0,...removed);
 return next;
}
export function MobileHomeEditor(p:Sheet&{locale:Language;records:Plugin[];initial:HomeSnapshot;done:(home:HomeSnapshot)=>void}){
 const t=(key:string,...values:(number|string)[])=>translate(p.locale,"mobileHome."+key,values);
 const base=signal(p.initial),draft=signal(p.initial.value),area=signal<typeof sections[number]>("cards"),choice=signal(-1),compare=signal(!!p.initial.conflict);
 const busy=signal(false),error=signal(""),uncertain=signal(false),drag=signal(-1),shift=signal(0);
 const locked=()=>busy()||uncertain();
 const catalog=[...entries(p.records),...entries(p.records,true)];
 const find=(route:string)=>catalog.find(entry=>entry.route===route);
 const name=(route:string)=>find(route)?.view.title[p.locale]??route+translate(p.locale,"workbench.unavailable");
 const limit=()=>area()==="icons"?9:area()==="tabs"?3:0;
 const rows=():{id:string;route:string;card?:HomeCard}[]=>area()==="cards"?draft().cards.map(card=>({id:card.id,route:card.view,card})):(draft()[area()] as string[]).map(route=>({id:route,route}));
 const available=()=>catalog.filter(({route,view})=>area()==="cards"?view.role==="secondary"&&view.bento&&(view.maxInstances==null||rows().filter(row=>row.route===route).length<view.maxInstances):view.role==="primary"&&!rows().some(row=>row.route===route));
 const sizeError=()=>homeSizeError(draft());
 const invalid=()=>draft().cards.findIndex(card=>card.id===sizeError()||find(card.view)?.view.bento?.options?.some(field=>Array.from(card.options?.[field.key]??"").length>(bounds(card.view,field.key)??field.maxLength??0)));
 const dirty=()=>JSON.stringify(draft())!==JSON.stringify(base().value);
 let scroll:ScrollRef,backNode:ViewRef,top=0,initialY=0,initialTop=0,pointer=0,from=-1;
 const heights=new Map<number,number>(),grips=new Map<string,ViewRef>();
 let wait:ReturnType<typeof setTimeout>,frame:number,pendingId="";
 function stop(){
  if(wait)clearTimeout(wait);if(frame)cancelAnimationFrame(frame);drag.set(-1);shift.set(0);from=-1;
 }
 cleanup(stop);
 function back(){
  if(busy())return;
  if(from!==-1)return stop();
  if(dirty())discardChanges(()=>p.locale==="zh",0,()=>backNode.focus(),p.back);else p.back();
 }
 p.register(back);
 function set(layout:HomeLayout){if(!locked()){pendingId="";error.set("");draft.set(layout);}}
 function move(index:number,to:number){
  if(locked()||to===index||to< -1||to>=rows().length)return;
  const key=area(),id=rows()[index].id;
  set({...draft(),[key]:reorder<string|HomeCard>(draft()[key],index,to)});
  if(to!==-1)requestAnimationFrame(()=>grips.get(id)?.focus());
 }
 function track(){
  const delta=pointer<100?-8:pointer>windowSize().height-44?8:0;
  if(delta)scroll.scrollTo({y:Math.max(0,top+delta),animated:false});
  shift.set(pointer-initialY+top-initialTop);
  frame=requestAnimationFrame(track);
 }
 function grip(index:number){
  return PanResponder.create({
   onStartShouldSetPanResponderCapture:(_,gesture)=>!locked()&&rows().length>1&&gesture.numberActiveTouches===1,
   onPanResponderGrant:event=>{
    stop();from=index;initialY=pointer=event.pageY;initialTop=top;
    const begin=()=>{drag.set(index);track();};
    if(event.pointerType==="mouse")begin();else wait=setTimeout(begin,300);
   },
   onPanResponderMove:(event,gesture)=>{
    pointer=event.pageY;
    if(gesture.numberActiveTouches!==1||drag()<0&&Math.abs(pointer-initialY)>8)stop();
   },
   onPanResponderTerminationRequest:()=>false,
   onPanResponderTerminate:stop,onPanResponderRelease:release
  }).panHandlers;
 }
 function release(){
  if(drag()<0)return stop();
  let distance=shift(),target=from;
  const step=Math.sign(distance);
  while(target+step>=0&&target+step<rows().length&&step){
   const height=heights.get(target+step)??52;
   if(Math.abs(distance)<height/2)break;
   target+=step;distance-=step*height;
   if(Math.sign(distance)!==step)break;
  }
  move(from,target);stop();
 }
 function update(card:HomeCard){set({...draft(),cards:draft().cards.map(row=>row.id===card.id?card:row)});}
 async function add(entry:Entry){
  const section=area();
  if(locked()||!available().includes(entry))return;
  if(section==="cards"){
   const id=await allocate();
   if(!available().includes(entry)||area()!==section)return;
   set({...draft(),cards:[...draft().cards,{view:entry.route,id,size:entry.view.bento?.defaultSize??"S"}]});
  }else if(rows().length<limit())set({...draft(),[section]:[...draft()[section],entry.route]});
 }
 function reset(clear:boolean){
  confirmAction(p.locale,t(clear?"clearPrompt":"restorePrompt"),t(clear?"clear":"restore"),async()=>set(clear?{schema:1,cards:[],icons:[],tabs:[]}:await createHome()));
 }
 async function check(){
  if(busy())return;
  busy.set(true);
  try{
   const latest=await readHome();
   if(!latest.conflict&&JSON.stringify(latest.value)===JSON.stringify(draft()))return p.done(latest);
   if(latest.state!==base().state){
    pendingId="";base.set(latest);choice.set(-1);compare.set(!!latest.conflict);
    error.set(t(latest.conflict?"conflict":"layoutChangedElsewhere"));
   }else error.set(t("saveFailed"));
   uncertain.set(false);
  }catch{error.set(t("uncertain"));}finally{busy.set(false);}
 }
 async function submit(){
  if(locked()||sizeError()||invalid()>=0)return;
  busy.set(true);
  try{
   pendingId||=await allocate();
   p.done(await saveHome(base(),draft(),pendingId));
  }
  catch{busy.set(false);uncertain.set(true);await check();}
  finally{busy.set(false);}
 }
 const box=()=>({backgroundColor:theme().surface,borderRadius:14});
 const heading=()=>({color:theme()["text-secondary"],fontSize:13,fontWeight:500 as const,marginHorizontal:4});
 function CompareLayouts(){
  const branches=base().conflict!.branches;
  const differences=sections.filter(section=>new Set(branches.map(({value})=>JSON.stringify(value[section]))).size>1);
const cards=(value:HomeLayout,ids=false)=>value.cards.map(card=>{
const fields=find(card.view)?.view.bento?.options;
const options=Object.entries(card.options??{}).map(([key,text])=>(fields?.find(field=>field.key===key)?.label?.[p.locale]??key)+" "+text);
return [name(card.view),card.size,...options,...(ids?["#"+card.id.slice(-6)]:[])].join(" ");
}).join(" · ");
const ids=differences.includes("cards")&&new Set(branches.map(({value})=>cards(value))).size===1;
const pad=()=>windowSize().width<=360?12:16;
return <View style={{gap:12,marginTop:8}}><Text style={{fontSize:13,lineHeight:20,marginBottom:pad()-12,color:theme()["text-secondary"]}}>{t("choose")}</Text>
{branches.map(({value},i)=><View role="button" focusable focusVisibleStyle={ring()} accessibilityLabel={t("version",i+1)} accessibilityState={{selected:choice()===i,disabled:locked()}} onPress={()=>{if(!locked()){choice.set(i);set(value);}}} style={{...box(),paddingHorizontal:pad(),paddingBottom:pad(),borderWidth:1,borderColor:choice()===i?theme().accent:theme()["border-soft"]}}>
<View class="flex-row items-center" style={{height:48,gap:8}}>
<View style={{width:18,height:18,borderRadius:9,borderWidth:choice()===i?5:1,borderColor:choice()===i?theme().accent:theme()["text-muted"]}}/>
<Label bold text={t("version",i+1)}/></View>
{sections.map(section=><View class="flex-row" style={{gap:8,paddingTop:8}}>
<View style={{flex:1}}><Text style={{color:theme()["text-secondary"],fontSize:13,lineHeight:20,fontWeight:500}}>{t(section)}</Text>
{differences.includes(section)&&<Text style={{color:theme().accent,fontSize:12,lineHeight:18,fontWeight:600}}>{t("different")}</Text>}</View>
<Text style={{flex:3,fontSize:13,lineHeight:20,color:theme().text,fontWeight:differences.includes(section)?500:400}}>{(section==="cards"?cards(value,ids):value[section].map(name).join(" · "))||t("empty")}</Text></View>)}
</View>)}
<View style={{alignSelf:"flex-start",opacity:(choice()<0||locked())?0.55:1}}><Button label={t("adjust")} variant="text" disabled={choice()<0||locked()} press={()=>compare.set(false)}/></View></View>;
 }
 function Options(props:{card:HomeCard;entry:Entry}){
  const card=props.card,definition=props.entry.view.bento!;
  return <View style={{paddingLeft:windowSize().width<=360?12:44,paddingRight:12,paddingBottom:12,gap:8}}>
  <Segments disabled={locked()} options={[t("small"),t("wide")]} selected={card.size==="S"?0:1} change={index=>{const size=index?"W":"S";if(definition.sizes.includes(size))update({...card,size});}}/>
  {(definition.options??[]).map(field=>{
   const label=field.label?.[p.locale]??field.key,max=bounds(card.view,field.key)??field.maxLength??0;
   const invalid=Array.from(card.options?.[field.key]??"").length>max;
   return <View><View class="flex-row items-center" style={{gap:4}}>
   <View style={{flex:1}}><Label text={label} small/></View>
   <Input accessibilityLabel={label} disabled={locked()} value={card.options?.[field.key]??""} style={{flex:3,paddingHorizontal:10,height:44,fontSize:14,color:theme().text,borderRadius:6,borderWidth:1,borderColor:invalid?theme().danger:theme()["input-border"],backgroundColor:theme()["input-bg"]}} onChange={({value})=>{
    const options={...card.options,[field.key]:value};
    if(!value)delete options[field.key];
    update({...card,options:Object.keys(options).length?options:undefined});
   }}/></View>{invalid&&<Label color={theme().danger} text={t("fieldLimit",label,max)} small/>}</View>;
  })}
  </View>;
 }
 return <View style={{flex:1,backgroundColor:theme().canvas}}>
 <Header locale={p.locale} title={t(compare()?"conflict":"edit")} label={t(compare()?"keep":"save")} back={back} bind={node=>backNode=node} save={submit} disabled={locked()||!!sizeError()||invalid()>=0||(compare()?choice()<0:!dirty()&&!base().conflict)}/>
 <Scroll class="flex-1" ref={node=>scroll=node} onScroll={event=>top=event.offset.y}><View style={{width:windowSize().width,paddingHorizontal:inset(windowSize().width<=360?12:16),paddingTop:8,paddingBottom:16,gap:12}}>
 {!!error()&&<Label text={error()} color={theme().warning}/>}
 {uncertain()&&<Button press={check} label={t("refresh")}/>}
 {(!!sizeError()||invalid()>=0)&&<Label color={theme().danger} text={invalid()>=0?t(sizeError()?"cardOverSize":"invalidCard",invalid()+1):t("overSize")}/>}
 {compare()?<CompareLayouts/>:<View style={{gap:12}}>
 <Segments wide options={sections.map(key=>t(key))} selected={sections.indexOf(area())} change={index=>{stop();area.set(sections[index]);}}/>
 <View class="flex-row justify-between" style={{marginTop:8}}><Text style={heading()}>{t(area())}</Text><Text style={heading()}>{rows().length+(limit()?" / "+limit():"")}</Text></View>
 {!rows().length&&<Label text={t("empty")}/>}
 <View style={{...box(),overflow:drag()>=0?"visible":"hidden",zIndex:drag()>=0?2:0}}>{rows().map(({id,route,card},i)=>
 <View onLayout={event=>heights.set(i,event.bounds.size.height)} style={{backgroundColor:theme().surface,borderRadius:drag()===i?14:0,outlineWidth:drag()===i?1:0,outlineColor:theme().accent,zIndex:drag()===i?2:0,transform:[{translateY:drag()===i?shift():0}]}}>
 {i>0&&drag()!==i&&<Divider left={44}/>}
 <View class="flex-row items-center" style={{minHeight:56}}>
 <View ref={node=>grips.set(id,node)} role="button" focusable focusVisibleStyle={ring()} accessibilityLabel={t("drag",name(route))} captureKeys={["ArrowUp","ArrowDown","Escape"]} onKeyDown={event=>{if(event.key==="Escape")stop();else if(event.key==="ArrowUp"?i>0:i+1<rows().length)move(i,i+(event.key==="ArrowUp"?-1:1));}}
 {...grip(i)} class="items-center justify-center" style={{width:44,height:44}}><Icon name="reeflat-grip" color={theme()["text-muted"]}/></View>
 {windowSize().width>360&&<Icon name={find(route)?.view.iconKey??"reeflat-component"} color={theme()["text-secondary"]}/>}<View class="flex-1 flex-row items-center" accessibilityLabel={name(route)} style={{marginLeft:8}}>
 <Text style={{flexShrink:1,numberOfLines:1,textOverflow:"ellipsis-middle",fontSize:14,color:theme().text}}>{find(route)?.view.title[p.locale]??route}</Text>
 {!find(route)&&<Text style={{fontSize:14,numberOfLines:1,color:theme().text}}>{translate(p.locale,"workbench.unavailable")}</Text>}</View>
 <Tool size={44} label={translate(p.locale,"workbench.moveUp")+name(route)} icon="reeflat-chevron-up" disabled={locked()||!i} press={()=>move(i,i-1)}/>
 <Tool size={44} label={translate(p.locale,"workbench.moveDown")+name(route)} icon="reeflat-chevron-down" disabled={locked()||i+1===rows().length} press={()=>move(i,i+1)}/>
 <Tool size={44} label={t("remove",name(route))} icon="reeflat-minus" disabled={locked()} press={()=>move(i,-1)}/>
 </View>
 {card&&find(route)?.view.bento&&<Options card={card} entry={find(route)!}/>}
 </View>)}</View>
 {(!limit()||rows().length<limit())&&<View style={{marginTop:8,gap:8}}><Text style={heading()}>{t(area()==="cards"?"addCard":"addEntry")}</Text>
 {!available().length&&<Label text={t("noComponents")}/>}
 <View style={box()}>{available().map((entry,i)=><View role="button" focusable focusVisibleStyle={ring()} accessibilityLabel={entry.view.title[p.locale]} class="flex-row items-center" onPress={()=>run(()=>add(entry))} style={{height:56,paddingHorizontal:12,gap:12}}>
 {i>0&&<Divider left={12}/>}
 <Icon name={entry.view.iconKey??"reeflat-component"}/><Text style={{flex:1,fontSize:15,color:theme().text}}>{entry.view.title[p.locale]}</Text><Icon name="reeflat-add" color={theme()["text-secondary"]}/></View>)}</View></View>}
 {!!base().conflict&&<Button variant="text" label={t("compare")} press={()=>confirmAction(p.locale,t("discardAdjust"),t("compare"),()=>{choice.set(-1);compare.set(true);})}/>}
 <View class="flex-row justify-between" style={{marginTop:6}}><Button variant="text" color={theme().danger} height={48} label={t("clear")} disabled={locked()||!sections.some(key=>draft()[key].length)} press={()=>reset(true)}/><Button variant="text" color={theme()["text-secondary"]} height={48} disabled={locked()} label={t("restore")} press={()=>reset(false)}/></View>
 </View>}</View></Scroll></View>;
}
