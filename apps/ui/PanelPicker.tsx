import {View,Text,Scroll,signal,platform,windowSize,type ViewRef} from "nsh";
import {canvasPoint} from "./layout";
import type {Point} from "./layers";
import {Input} from "./FormControls";
import {appearanceTokens as theme} from "./native-appearance";
import {Button,Icon,ring,run} from "./ShellControls";
import {layers,presentLayer} from "./LayerHost";
import {permits,readPlugins,type Plugin,type Declaration,type Member,type Locale} from "./workbench";

export function presentPicker(locale:Locale,top:number,panels:Member[],add:(plugin:Plugin,view:Declaration,drop?:Point)=>Promise<void>,origin?:ViewRef,catalog:Plugin[]=[],canvas?:ViewRef){
 const zh=locale==="zh",third=signal(false),query=signal(""),active=signal<Plugin|null>(null);
 const rows=signal<Plugin[]>(catalog),failed=signal(false),focused=signal(false);
 const width=()=>Math.min(20*parseFloat(theme()["type-font-size"]),windowSize().width-32);
 let palette:ViewRef;
 let focusSearch:()=>void=()=>{};
 const load=()=>readPlugins().then(list=>{rows.set(list);failed.set(false);}).catch(()=>failed.set(true));
 if(!catalog.length)void load();
 const choose=async(plugin:Plugin,view?:Declaration,drop?:Point)=>{
  if(!view){active.set(plugin);return;}
  if(await layers.dismiss("programmatic"))await add(plugin,view,drop);
 };
 function cards(){
  const parent=active();
  const list:{plugin:Plugin;view?:Declaration}[]=parent?parent.views.map(view=>({plugin:parent,view})):
   rows().filter(plugin=>plugin.trustedBuiltin!==third()&&[plugin.key,plugin.name.zh,plugin.name.en,...plugin.views.map(view=>view.title[locale])].join(" ").toLowerCase().includes(query().trim().toLowerCase())).map(plugin=>({plugin}));
  if(failed())return <Button label={zh?"重试":"Retry"} press={load}/>;
  if(!list.length)return <Text style={{fontSize:14,color:theme()["text-muted"]}}>{zh?"没有可用组件":"No components available"}</Text>;
  return list.map(({plugin,view})=>{
   const enabled=!view||permits(plugin,view,panels);
   const label=(view?.title??plugin.name)[locale];
   let start:Point|undefined,dragged=false;
   return <View class="flex-row items-center" role="button" accessibilityLabel={label} focusable disabled={!enabled} focusVisibleStyle={ring()}
    style={{width:(width()-50)/2,height:44,borderRadius:6,borderWidth:1,borderColor:"transparent",paddingHorizontal:10,gap:8,opacity:enabled?1:.45,backgroundColor:"transparent"}}
    hoverStyle={{backgroundColor:theme()["button-hover-bg"]}} onPress={()=>{if(!dragged)run(()=>choose(plugin,view));}}
    onTouchStart={event=>{dragged=false;start=enabled&&view?{x:event.pageX,y:event.pageY}:undefined;}}
    onTouchMove={event=>{if(start&&Math.hypot(event.pageX-start.x,event.pageY-start.y)>6)dragged=true;}}
    onTouchCancel={()=>{start=undefined;dragged=false;}}
    onTouchEnd={event=>{
     if(start&&dragged&&view&&enabled){
      const x=event.pageX,y=event.pageY;
      run(async()=>{
       const area=await palette.measure();
       if(!area||layers.top()?.key!=="panel-palette")return;
       const {pagePosition:origin,bounds:{size}}=area;
       if(x>=origin.x&&y>=origin.y&&x<=origin.x+size.width&&y<=origin.y+size.height)return;
       const board=await canvas?.measure();
       const point=board&&canvasPoint({x,y},board);
       if(point&&layers.top()?.key==="panel-palette")await choose(plugin,view,point);
      });
     }
     start=undefined;
    }}>
    <Icon name={view?.iconKey??plugin.views[0].iconKey??"reeflat-puzzle"} color={theme()["text-secondary"]}/><Text style={{numberOfLines:1,textOverflow:"ellipsis",fontSize:14,fontWeight:500,color:theme().text}}>{label}</Text>
   </View>;
  });
 }
 presentLayer({key:"panel-palette",kind:"popover",placement:"palette",titlebar:top,initialFocus:()=>focusSearch(),returnFocus:()=>origin?.focus(),
 content:()=><View ref={node=>palette=node} style={{width:width(),padding:16,gap:12,borderRadius:10,borderWidth:1,borderColor:theme()["popover-border"],backgroundColor:theme()["popover-bg"]}}>
  {active()?<Button variant="ghost" icon="reeflat-chevron-left" label={active()!.name[locale]} press={()=>active.set(null)}/>:<>
  <View class="flex-row" style={{gap:4}}>
   {[false,true].map(external=><Button variant="ghost" width={(width()-38)/2} fontSize={13.07} height={32} label={external?(zh?"第三方":"Third-party"):(zh?"内置":"Built-in")} color={external!==third()?theme()["tab-text"]:undefined} selected={external===third()} press={()=>third.set(external)}/>)}
  </View>
  <View class="flex-row items-center" style={{height:platform.os==="android"||platform.os==="ios"?46:38,borderRadius:6,paddingHorizontal:10,gap:8,borderWidth:1,borderColor:focused()?theme()["input-focus-border"]:theme()["input-border"],backgroundColor:theme()["input-bg"]}}>
   <Icon name="reeflat-search" size={16} color={theme()["text-muted"]}/>
   <Input variant="joined" ref={node=>focusSearch=()=>node?.focus()} class="flex-1" placeholder={zh?"搜索组件":"Search components"} accessibilityLabel={zh?"搜索组件":"Search components"} value={query()} onChange={event=>query.set(event.value)} onCompositionChange={event=>layers.composition(event.composing)} onFocus={()=>focused.set(true)} onBlur={()=>focused.set(false)} style={{fontSize:14,color:theme().text,}}/>
  </View></>}
  <Scroll style={{maxHeight:Math.max(44,windowSize().height-top-220)}}><View class="flex-row" style={{padding:4,gap:8,flexWrap:"wrap"}}>{cards()}</View></Scroll>
 </View>});
}
