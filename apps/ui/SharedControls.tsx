import {View,Text,Image,Scroll,signal,effect,cleanup,type ScrollRef,type ViewRef,type GestureResponderEvent} from "nsh";
import {ViewOwner} from "./view-host";
import {Input} from "nsh/base";
import {Button,ring} from "./ShellControls";
import type {JSX} from "nsh/jsx-runtime";
import {icons} from "./icons";
import {appearanceTokens as theme,semanticIcons} from "./native-appearance";
import {translate,type Language} from "./language";
import {paletteColors,listWindow,sidebarSize,summaryList,resourceImage,resourceTile,horizontalSwipe,type SummaryPage,type SummaryItem} from "./shared-controls";
import {presentLayer,layers} from "./LayerHost";
export function LoadMore(props:{label:string;disabled?:boolean;busy:boolean;onPress:()=>void}){
 return <View role="button" focusable disabled={props.disabled||props.busy} accessibilityLabel={props.label} accessibilityState={{busy:props.busy,disabled:!!props.disabled||props.busy}} onPress={props.onPress}><Text style={{color:theme()["button-text"]}}>{props.label}</Text></View>;
}
export function SummaryCard(props:{title:string;locale:Language;available:boolean;visible:boolean;readOnly:boolean;version:string;scope:string;load:()=>Promise<SummaryPage>;open:(id:string)=>Promise<unknown>;empty:string;limit?:number}){
 const tick=signal(0),failure=signal(false),busy=signal(false);const page=summaryList(()=>tick.set(tick()+1));
 const t=(key:string)=>translate(props.locale,key);
 effect(()=>{void props.version;if(props.visible||!props.available)void page.refresh(JSON.stringify([props.scope,props.locale,props.readOnly]),props.available,props.load);});
 cleanup(()=>page.dispose());
 const state=()=>{tick();return page.state();};
 async function open(item:SummaryItem){if(busy()||!props.available)return;busy.set(true);failure.set(false);try{await props.open(item.id);}catch{failure.set(true);}finally{busy.set(false);}}
 return <View role="group" accessibilityLabel={props.title}><Text>{props.title}</Text>
 {state().phase==="loading"&&<Text>{t("sdk.loading")}</Text>}
 {(state().phase==="failed"||failure())&&<Text role="alert">{t("sdk.loadMoreFailed")}</Text>}
 {props.available&&state().phase==="ready"&&!state().rows.length&&<Text>{props.empty}</Text>}
 {(props.limit===undefined?state().rows:state().rows.slice(0,props.limit)).map(item=><View role="button" disabled={busy()||!props.available} accessibilityLabel={item.title} onPress={()=>void open(item)}><Text>{item.title}</Text>{!!item.detail&&<Text>{item.detail}</Text>}</View>)}
 {state().more&&<LoadMore label={t("sdk.loadMore")} busy={state().paging} disabled={!props.available} onPress={()=>void page.more()}/>}
 </View>;
}
export function ColorPicker(props:{label:string;value:string;locale:Language;disabled?:boolean;touch?:boolean;palette?:string;onChange:(value:string)=>void}){
 let trigger:ViewRef;
 const preview=signal<string|undefined>(undefined),selected=()=>preview()??props.value.toLowerCase();
 const size=()=>props.touch?44:32,t=(key:string)=>translate(props.locale,"sdk."+key);
 const open=async()=>{
  if(props.disabled)return;
  const measured=await trigger.measure();if(!measured)return;
  const colors=()=>paletteColors(props.palette??theme()["color-palette"]),draft=signal(props.value||colors()[0]||"");
  const choose=(color:string)=>{if(!props.disabled&&(!color||/^#[a-f0-9]{6}$/i.test(color))){preview.set(color.toLowerCase());props.onChange(color.toLowerCase());}};
  presentLayer({key:"color-"+props.label,kind:"popover",keyboard:true,placement:"anchor",anchor:{...measured.pagePosition,...measured.bounds.size},returnFocus:()=>{preview.set(undefined);trigger.focus();},
   content:()=><View style={{width:props.touch?244:224,padding:12,gap:8,backgroundColor:theme().surface,borderWidth:1,borderColor:theme().border,borderRadius:8}}>
    <View role="radiogroup" accessibilityLabel={t("color")} class="flex-row flex-wrap">
     {colors().map(color=><View role="radio" focusable focusVisibleStyle={ring()} class="items-center justify-center" accessibilityLabel={t("color2")+color}
       accessibilityState={{checked:selected()===color}} disabled={props.disabled} style={{width:"25%",height:size()}} onPress={()=>{draft.set(color);choose(color);}}>
       <View style={{backgroundColor:color,width:22,height:22,borderRadius:11,outlineWidth:selected()===color?2:0,outlineColor:theme().accent,outlineOffset:2}}/>
     </View>)}
    </View>
    <View class="flex-row items-center" style={{gap:10}}><Text style={{color:theme().text}}>{t("customColor")}</Text>
     <Input accessibilityLabel={t("customColor")} readonly={props.disabled} value={draft()} maxLength={7} onChange={event=>{draft.set(event.value);if(event.value)choose(event.value);}} focusStyle={{borderColor:theme().accent}}
      style={{flex:1,height:size(),color:theme().text,borderWidth:1,borderColor:theme()["input-border"],paddingHorizontal:8,borderRadius:6}}/>
    </View>
    <Button variant="text" height={size()} label={t("noColor")} disabled={props.disabled||!selected()} press={()=>{draft.set("");choose("");}}/>
   </View>});
 };
 return <View ref={node=>trigger=node} role="button" focusable focusVisibleStyle={ring()} class="items-center justify-center" style={{width:size(),height:size(),opacity:props.disabled?0.5:1}} disabled={props.disabled} accessibilityLabel={props.label} onPress={()=>void open()}><View style={{width:16,height:16,borderRadius:8,borderWidth:selected()?0:1,borderColor:theme()["text-secondary"],backgroundColor:selected()||"transparent"}}/></View>;
}
export function IconPicker(props:{label:string;value?:string;disabled?:boolean;onSelect:(icon:keyof typeof icons)=>void;names?:readonly(keyof typeof icons)[]}){
 let anchor:ViewRef;async function open(){if(props.disabled)return;const measured=await anchor.measure();if(!measured)return;
 presentLayer({key:"icons-"+props.label,kind:"popover",placement:"anchor",anchor:{...measured.pagePosition,...measured.bounds.size},returnFocus:()=>anchor.focus(),
 content:()=><Scroll><View class="flex-row flex-wrap">{(props.names??Object.keys(icons) as (keyof typeof icons)[]).map(name=><View role="button" focusable accessibilityLabel={name} disabled={props.disabled} onPress={async()=>{if(await layers.dismiss("programmatic"))props.onSelect(name);}}>
 <Image src={semanticIcons()[name]} style={{width:24,height:24,tintColor:theme().text}}/></View>)}</View></Scroll>});}
 return <View ref={node=>anchor=node} role="button" focusable accessibilityLabel={props.label} disabled={props.disabled} onPress={()=>void open()}><Text>{props.label}</Text></View>;
}
export function VirtualList<Row>(props:{rows:readonly Row[];footer?:()=>JSX.Element;onEnd?:()=>void;bind?:(scroll:(index:number)=>void)=>void;identify:(row:Row)=>string;render:(row:Row,index:number)=>JSX.Element}){
 const owner=ViewOwner();
 let anchor=owner?.offset()??0;
 const viewport=signal({top:anchor,height:0}),revision=signal(0),sizes=new Map<string,number>();
 const range=()=>{revision();const box=viewport();return listWindow(props.rows.map(props.identify),sizes,box.top,box.height);};
 let scroll:ScrollRef;
 effect(()=>{
  if(!props.footer)return;
  const {top,height}=viewport();
  if(owner&&!owner.foreground())return;
  if(height&&top+height+80>=range().offsets.at(-1)!){
   const frame=requestAnimationFrame(()=>props.onEnd?.());
   return ()=>cancelAnimationFrame(frame);
  }
 });
 props.bind?.(index=>{const offsets=range().offsets,{height,top}=viewport();if(index>=0&&index+1<offsets.length&&(offsets[index]<top||offsets[index+1]>top+height))scroll?.scrollTo({y:Math.max(0,offsets[index]-height/2),animated:false});});
 return <Scroll ref={node=>scroll=node} contentOffset={{y:anchor}} class="flex-1" onLayout={event=>{const old=viewport(),height=event.bounds.size.height;if(!height)return;
   if(anchor&&props.rows.length){scroll?.scrollTo({y:anchor,animated:false});anchor=0;}
   if(height!==old.height)viewport.set({...old,height});}}
  onScroll={event=>{if(anchor||owner&&!owner.foreground())return;owner?.scrolled(event.offset.y);const old=viewport();if(old.top!==event.offset.y)viewport.set({...old,top:event.offset.y});if(!props.footer&&event.offset.y+old.height>=range().offsets.at(-1)!-8)props.onEnd?.();}}>
 <View style={{height:range().top}}/>{props.rows.slice(range().first,range().end).map((row,offset)=><View onLayout={event=>{const key=props.identify(row),height=event.bounds.size.height;if(height>0&&sizes.get(key)!==height){sizes.set(key,height);revision.set(revision()+1);}}}>{props.render(row,range().first+offset)}</View>)}<View style={{height:range().bottom}}/>{props.footer?.()}
 </Scroll>;
}
export function ResourcePreview(props:{label:string;rows:readonly {id:string;name:string;icon?:keyof typeof icons}[];locale:Language;
 available:boolean;loading:boolean;failed:boolean;empty?:string;selected?:string;flow:"row"|"column";size:number;loadIcon:(id:string)=>Promise<unknown>;open:(id:string)=>void}){
 const layout=signal({width:0,height:0}),space=()=>parseFloat(theme().space),caption=()=>parseFloat(theme()["type-size-small"]);
 const tile=()=>resourceTile(props.size,space(),caption()), column=()=>props.flow==="column"&&layout().width>320;
 const phrase=(key:string)=>translate(props.locale,key);
 function Entry({item}:{item:typeof props.rows[number]}){
  const picture=signal<string|null>(null);
  let active=true,sequence=0;
  effect(()=>{const ticket=++sequence;picture.set(null);if(props.available)void props.loadIcon(item.id).then(value=>{if(active&&ticket===sequence)picture.set(resourceImage(value));}).catch(()=>{});});
  cleanup(()=>{active=false;sequence++;});
  const selected=()=>item.id===props.selected;
  return <View role="button" focusable disabled={!props.available} accessibilityLabel={item.name} accessibilityState={{selected:selected()}} onPress={()=>{if(props.available)props.open(item.id);}}
    style={{width:tile().width,height:tile().height,padding:space(),gap:space()*1.5,alignItems:"center",borderRadius:parseFloat(theme().radius),borderWidth:1,borderColor:selected()?theme().accent:"transparent",backgroundColor:selected()?theme()["surface-selected"]:"transparent"}}>
   {picture()?<Image src={picture()!} style={{width:props.size,height:props.size}}/>:item.icon?<Image src={semanticIcons()[item.icon]} style={{width:props.size,height:props.size,tintColor:theme()["text-muted"]}}/>:null}
   <View style={{maxHeight:caption()*3,overflow:"hidden"}}><Text style={{fontSize:caption(),lineHeight:caption()*1.5,color:theme().text,textAlign:"center"}}>{item.name}</Text></View>
  </View>;
 }
 function cells(){
  const rows=props.rows;
  if(!column())return <View class="flex-row flex-wrap" style={{gap:space()*2,padding:space()*2}}>{rows.map(item=><Entry item={item}/>)}</View>;
  const count=Math.max(1,Math.floor((layout().height-2*space())/(tile().height+2*space())));
  const groups=Array.from({length:Math.ceil(rows.length/count)},(_,index)=>rows.slice(index*count,(index+1)*count));
  return <View class="flex-row" style={{gap:space()*2,padding:space()*2}}>{groups.map(group=><View style={{gap:space()*2}}>{group.map(item=><Entry item={item}/>)}</View>)}</View>;
 }
 return <View class="flex-1" role="group" accessibilityLabel={props.label} onLayout={event=>{const next=event.bounds.size,previous=layout();if(next.width!==previous.width||next.height!==previous.height)layout.set(next);}}>
   {props.failed?<Text role="alert" style={{color:theme()["text-muted"],fontSize:caption()}}>{phrase("sdk.loadMoreFailed")}</Text>:
    props.loading?<Text>{phrase("sdk.loading")}</Text>:
    props.available&&props.rows.length?<Scroll horizontal={column()}>{cells()}</Scroll>:props.empty?<Text style={{fontSize:caption(),color:theme()["text-muted"]}}>{props.empty}</Text>:null}
 </View>;
}
export function SwipeSurface(props:{width:number;enabled:boolean;interactive?:(event:GestureResponderEvent)=>boolean;
 children?:JSX.Element;onSwipe:(direction:"left"|"right")=>void}){
 const gesture=horizontalSwipe(direction=>props.onSwipe(direction));
 return <View onTouchStart={event=>gesture.begin(event.identifier,event.pageX,event.pageY,props.width,props.enabled,props.interactive?.(event))}
   onTouchMove={event=>{if(gesture.move(event.identifier,event.pageX,event.pageY))event.stopPropagation();}}
   onTouchEndCapture={event=>{gesture.finish(event.identifier,event.pageX);if(gesture.suppress())event.stopPropagation();}}
   onTouchCancel={event=>gesture.finish(event.identifier,event.pageX,true)}>{props.children}</View>;
}
export function SidebarSeparator(props:{name:string;width:number;container:number;min?:number;max?:number;edge?:"start"|"end";onResize:(width:number)=>void;onCommit:(width:number)=>void}){
 const limits=()=>sidebarSize(props.name,props.container,props.min,props.max,props.edge);let drag:{x:number;width:number;id:number}|undefined;
 return <View role="adjustable" focusable accessibilityLabel={props.name} captureKeys={["Home","End","ArrowLeft","ArrowRight","Escape"]} onKeyDown={event=>{
  if(event.key==="Escape"&&drag){props.onResize(drag.width);drag=undefined;return;}
  const next=limits().key(props.width,event.key,event.modifiers.shift);if(next!==undefined){props.onResize(next);props.onCommit(next);}
 }} onTouchStart={event=>{drag={width:props.width,x:event.pageX,id:event.identifier};}} onTouchMove={event=>{if(drag&&event.identifier===drag.id)props.onResize(limits().drag(drag.width,event.pageX-drag.x));}}
 onTouchEnd={event=>{if(!drag||event.identifier!==drag.id)return;const width=limits().drag(drag.width,event.pageX-drag.x);drag=undefined;props.onCommit(width);}}
 onTouchCancel={()=>{if(drag){props.onResize(drag.width);drag=undefined;}}} style={{width:8,alignSelf:"stretch"}}/>;
}
