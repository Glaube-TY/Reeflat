import {View,Text,Scroll,Image,signal,computed,effect,cleanup,pixelRatio,type ViewRef,type ScrollRef} from "nsh";
import {Tooltip} from "nsh/base";
import {Icon,contextMenu,ring,type Item} from "./ShellControls";
import {appearanceTokens as theme} from "./native-appearance";
import {translate,type Language} from "./language";
import {resourceIconPixels,resourceImage,resourceTile,type ResourceDisplay} from "./shared-controls";
import type {ResourceItem} from "../../sdk/plugin/resource-client";
import type {Point} from "./layers";

export type ResourceRow=ResourceItem&{depth?:number;expanded?:boolean};
export function sortResources<T extends ResourceItem>(items:T[],display:ResourceDisplay,locale:string){
 if(display.sort==="default")return display.descending?[...items].reverse():items;
 const compare=typeof Intl!=="undefined"&&Intl.Collator?new Intl.Collator(locale,{numeric:true,sensitivity:"base"}).compare:
  (a:string,b:string)=>a.toLowerCase().replace(/\d+/g,n=>n.padStart(20,"0")).localeCompare(b.toLowerCase().replace(/\d+/g,n=>n.padStart(20,"0")));
 const type=(item:T)=>item.kind==="file"?(item.title.includes(".")?item.title.split(".").at(-1)!:""):item.kind;
 return [...items].sort((a,b)=>{
  const folders=Number(b.kind==="directory")-Number(a.kind==="directory");
  const order=(display.sort==="type"?compare(type(a),type(b)):0)||compare(a.title,b.title)||compare(a.id,b.id);
  return folders||(display.descending?-order:order);
 });
}
export function displayActions(display:ResourceDisplay,locale:Language,disabled:boolean,change:(patch:Partial<ResourceDisplay>)=>void):Item[]{
 function choices<K extends keyof ResourceDisplay>(key:K,values:ResourceDisplay[K][],labels:string[],divide=false){
  return values.map((value,index)=>({label:translate(locale,"sdk.resource."+labels[index]),checked:display[key]===value,disabled,divider:divide&&index===0,press:()=>change({[key]:value})}));
 }
 return [{label:translate(locale,"sdk.view"),icon:"reeflat-grid-3x3",children:[
  ...choices("iconSize",["small","medium","large"],["smallIcons","mediumIcons","largeIcons"]),
  ...choices("flow",["row","column"],["acrossThenDown","downThenAcross"],true)
 ]},{label:translate(locale,"sdk.sortBy"),icon:"reeflat-arrow-up-wide-narrow",children:[
  ...choices("sort",["default","name","type"],["defaultOrder","name","type"]),
  ...choices("descending",[false,true],["ascending","descending"],true)
 ]}];
}
export function resourceMenu(origin:ViewRef,point:Point,items:Item[],locale:Language,touch:boolean){
 contextMenu("button",point,items,[],locale,origin,undefined,touch);
}
export function ResourceTool(p:{label:string;icon:string;touch:boolean;selected?:boolean;disabled?:boolean;press:(node:ViewRef)=>void}){
 let node:ViewRef;
 return <View ref={ref=>node=ref} role="button" accessibilityLabel={p.label} tooltip={<Tooltip style={{padding:6,borderRadius:6,backgroundColor:theme()["menu-bg"]}}><Text style={{fontSize:12,color:theme().text}}>{p.label}</Text></Tooltip>} focusable disabled={p.disabled} class="items-center justify-center" onPress={()=>p.press(node)}
  style={{width:p.touch?48:36,height:p.touch?48:36,borderRadius:6,backgroundColor:p.selected?theme()["surface-soft"]:"transparent",opacity:p.disabled?.5:1}} hoverStyle={{backgroundColor:theme()["row-hover-bg"]}} focusVisibleStyle={ring()}>
  <Icon name={p.icon} size={18} color={p.selected?theme().accent:theme()["text-muted"]}/>
 </View>;
}
export function resourceGeometry(width:number,height:number,display:ResourceDisplay,tree:boolean,touch:boolean,fitItems?:number){
 const size=tree?18:display.iconSize==="large"?64:display.iconSize==="small"?32:48;
 const tile=resourceTile(size,4,12.133);
 const fit=fitItems!==undefined,column=!tree&&display.flow==="column"&&(!fit||width>320),gap=tree?0:8;
 const horizontal=column&&!fit;
 const columns=Math.max(1,Math.floor((width-gap)/(tile.width+gap)));
 const count=tree?1:column?Math.max(1,Math.floor((height-gap)/(tile.height+gap)),Math.ceil((fitItems??0)/columns)):columns;
 const cellWidth=tree?width:column?tile.width:Math.max(1,(width-gap)/count-gap);
 const cellHeight=tree?(touch?44:30):tile.height;
 return {size,column,horizontal,count,gap,cellWidth,cellHeight,step:horizontal?cellWidth+gap:cellHeight+gap,extent:horizontal?width:height};
}
export function adjacent(key:string,index:number,length:number,count:number,column:boolean){
 const cross=column?["ArrowUp","ArrowDown"]:["ArrowLeft","ArrowRight"];
 if(!["Home","End","ArrowUp","ArrowDown","ArrowLeft","ArrowRight"].includes(key))return index;
 if(key==="Home")return 0;
 if(key==="End")return length-1;
 if(key===cross[0]&&index%count===0||key===cross[1]&&index%count===count-1)return index;
 const direction=key==="ArrowUp"||key==="ArrowLeft"?-1:1;
 const next=index+direction*(cross.includes(key)?1:count);
 return next<0?index:Math.min(next,length-1);
}
export type ResourceCursor={focus:(id:string)=>void;reset:()=>void};
export function opensOnPress(row:ResourceRow,clicks:number,touch:boolean,browser:boolean){
 if(clicks===0||touch)return true;
 if(browser&&row.uri&&!/[\s\u0000-\u001f\u007f]/.test(row.uri)){
  try{
   const url=new URL(row.uri);
   if(["http:","https:"].includes(url.protocol)&&url.hostname&&!url.username&&!url.password)return clicks===1;
  }catch{}
 }
 return clicks===2;
}
export function ResourceList(p:{items:ResourceRow[];fitWidth?:boolean;browser?:boolean;tree:boolean;touch:boolean;display:ResourceDisplay;scope:string;label:string;busy:boolean;selected:string;
 select:(id:string)=>void;activate:(item:ResourceRow,toggle?:boolean)=>void;expandLabel:(open:boolean)=>string;menu:(item:ResourceRow,node:ViewRef,point?:Point)=>void;icon:(id:string,pixels:number)=>Promise<unknown>;bind:(cursor:ResourceCursor)=>void}){
 const bounds=signal({width:0,height:0}),offset=signal(0);
 const geometry=computed(()=>resourceGeometry(bounds().width,bounds().height,p.display,p.tree,p.tree&&p.touch,p.fitWidth?p.items.length:undefined));
 let scroll:ScrollRef;
 const nodes=new Map<string,ViewRef>(),images=new Map<string,Promise<string|null>>();
 let tail=Promise.resolve();
 function readIcon(id:string,size:number){
  const pixels=resourceIconPixels(size,pixelRatio()),scope=p.scope,key=JSON.stringify([scope,id,pixels]);
  let promise=images.get(key);
  if(!promise){
   promise=tail.then(async()=>{
    if(!nodes.has(id)||p.scope!==scope||p.busy){images.delete(key);return null;}
    try{return resourceImage(await p.icon(id,pixels));}catch{images.delete(key);return null;}
   });
   images.set(key,promise);
   tail=promise.then(()=>{});
  }
  return promise;
 }
 effect(()=>{void p.scope;images.clear();});
 function move(index:number){
  const row=p.items[index];if(!row)return;
  const g=geometry(),start=(g.column&&!g.horizontal?index%g.count:Math.floor(index/g.count))*g.step,end=start+g.step+g.gap;
  const position=Math.max(0,start<offset()?start:end>offset()+g.extent?end-g.extent:offset());
  scroll.scrollTo(g.horizontal?{x:position,animated:false}:{y:position,animated:false});
  offset.set(position);p.select(row.id);
  requestAnimationFrame(()=>nodes.get(row.id)?.focus());
 }
 p.bind({focus:id=>nodes.get(id)?.focus(),reset:()=>{offset.set(0);scroll?.scrollTo({x:0,y:0,animated:false});}});
 const first=computed(()=>Math.max(0,Math.floor(offset()/geometry().step)-2));
 const visible=computed(()=>{
  const g=geometry(),start=first(),end=start+Math.ceil(g.extent/g.step)+5,items=p.items;
  if(!g.column||g.horizontal)return items.slice(start*g.count,end*g.count).map((row,i)=>({row,index:start*g.count+i}));
  const rows=[];
  for(let base=0;base<items.length;base+=g.count){
   for(let i=start;i<Math.min(end,g.count)&&base+i<items.length;i++)rows.push({row:items[base+i],index:base+i});
  }
  return rows;
 });
 const length=computed(()=>(geometry().column&&!geometry().horizontal?Math.min(p.items.length,geometry().count):Math.ceil(p.items.length/geometry().count))*geometry().step+geometry().gap);
 function Entry({row,index}:{row:ResourceRow;index:number}){
  const image=signal<string|null>(null),selected=()=>p.selected===row.id;
  let node:ViewRef;
  cleanup(()=>{if(nodes.get(row.id)===node)nodes.delete(row.id);});
  effect(()=>{
   const scope=p.scope,size=geometry().size;
   if(p.busy)return;
   image.set(null);
   void readIcon(row.id,size).then(source=>{if(scope===p.scope&&size===geometry().size)image.set(source);});
  });
  let held=false;
  const activate=()=>{if(!p.busy)p.activate(row);};
  const menu=(point?:Point)=>{if(!p.busy){p.select(row.id);p.menu(row,node,point);}};
  const indent=()=>Math.min((row.depth??0)*16,Math.max(0,bounds().width-96));
  const position=()=>{
   const g=geometry(),line=Math.floor(index/g.count),slot=index%g.count;
   return {top:g.gap+(g.column?slot:line)*(g.cellHeight+g.gap),left:g.gap+(g.column?line:slot)*(g.cellWidth+g.gap),width:g.cellWidth,height:g.cellHeight};
  };
  return <View class="absolute flex-row" style={{...position(),paddingLeft:p.tree?indent():0,backgroundColor:selected()?theme()["surface-selected"]:"transparent",borderRadius:p.tree?0:6}}>
   {p.tree&&<View class="items-center justify-center" role="button" accessibilityLabel={p.expandLabel(!!row.expanded)} disabled={row.expanded===undefined} focusVisibleStyle={ring()} onPress={()=>{if(!p.busy)p.activate(row,true);}} style={{width:p.touch?44:18,height:p.touch?44:24,alignSelf:"center"}}>
    <Icon name={row.expanded?"reeflat-chevron-down":"reeflat-chevron-right"} size={14} color={row.expanded===undefined?"transparent":theme()["text-muted"]}/>
   </View>}
   <View ref={ref=>{node=ref;nodes.set(row.id,ref);}} role="button" accessibilityLabel={row.title} focusable onFocus={()=>p.select(row.id)} focusVisibleStyle={{...ring(),outlineOffset:p.tree?-2:2}} hoverStyle={{backgroundColor:theme()["row-hover-bg"]}}
    style={{flex:1,flexDirection:p.tree?"row":"column",alignItems:"center",padding:p.tree?0:4,paddingHorizontal:4,gap:p.tree?4:6,borderWidth:p.tree?0:1,borderColor:selected()?theme().accent:"transparent",borderRadius:p.tree?0:6}}
    onTouchStartCapture={()=>held=false}
    onLongPress={event=>{if(p.touch){held=true;menu(event.pagePosition);}}}
    onPress={event=>{if(held||p.busy)return;node.focus();p.select(row.id);if(opensOnPress(row,event.clickCount,p.touch&&!p.tree,!!p.browser))activate();}}
    onContextMenu={event=>{if(!held)menu(event.pagePosition);}} captureKeys={["ArrowLeft","ArrowRight","ArrowUp","ArrowDown","Home","End","Enter","shift+f10"]}
    onKeyDown={event=>{
     const key=event.key;
     if(key==="F10"||key==="ContextMenu"){if(key==="ContextMenu"||event.modifiers.shift)menu();return;}
     if(key==="Enter"){activate();return;}
     if(!key.startsWith("Arrow")&&key!=="Home"&&key!=="End")return;
     if(p.tree&&(key==="ArrowRight"||key==="ArrowLeft")){
      if(row.expanded===(key==="ArrowLeft"))activate();
      else if(key==="ArrowLeft")move(p.items.findIndex(item=>item.id===row.id.split("/").slice(0,-1).join("/")));
      else if(row.expanded&&(p.items[index+1]?.depth??0)>(row.depth??0))move(index+1);
      return;
     }
     move(adjacent(key,index,p.items.length,geometry().count,geometry().column));
    }}>
    {image()?<Image src={image()!} style={{width:geometry().size,height:geometry().size}}/>:<Icon name={row.kind==="directory"?"reeflat-files":row.kind==="file"?"reeflat-notes":row.kind==="link"?"reeflat-link":"reeflat-launcher"} size={geometry().size} color={theme()["text-muted"]}/>}
    <Text style={{numberOfLines:p.tree?1:2,fontSize:12.133,lineHeight:18.2,color:p.tree&&selected()?theme().accent:theme().text,textAlign:p.tree?"left":"center",flexShrink:1}}>{row.title}</Text>
   </View>
  </View>;
 }
 return <Scroll class="flex-1" accessibilityLabel={p.label} horizontal={geometry().horizontal} ref={ref=>scroll=ref} onLayout={event=>bounds.set(event.bounds.size)} onScroll={event=>offset.set(geometry().horizontal?event.offset.x:event.offset.y)}>
  <View style={{width:geometry().horizontal?length():bounds().width,height:geometry().horizontal?bounds().height:length()}}>
   {visible().map(entry=><Entry row={entry.row} index={entry.index}/>)}
  </View>
 </Scroll>;
}
