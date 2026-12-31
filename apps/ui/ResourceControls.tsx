import {View,Text,Scroll,Image,signal,computed,effect,cleanup,untracked,pixelRatio,type ViewRef,type ScrollRef} from "nsh";
import {Tooltip} from "nsh/base";
import {Icon,Commands,ring,type Item} from "./ShellControls";
import {appearanceTokens as theme} from "./native-appearance";
import {translate,type Language} from "./language";
import {resourceIconPixels,resourceTile,type ResourceDisplay} from "./shared-controls";
import {resourceIdentity,resourcePictures} from "./resource-icons";
import {authorization} from "./workbench";
import type {ResourceItem} from "../../sdk/plugin/resource-client";
import {streamWindow,type WindowPage} from "./StreamList";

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
export function resourceWindow<T extends ResourceItem,P extends WindowPage<T>>(capacity=8){
 const pages=streamWindow<T,P>(row=>row.id,capacity);
 let edge:T|undefined;
 function viewport(visible:ResourceRow[],backward:boolean){
  if(pages.busy()||pages.error())return;
  const rows=pages.rows(),first=rows[0],last=rows.at(-1);
  if(!first||!last)return;
  const shown=new Set(visible.map(item=>item.id));
  const before=backward&&shown.has(first.id)&&pages.back(),after=shown.has(last.id)&&pages.more();
  if(!before&&!after){edge=undefined;return;}
  const request=before?first:last;
  if(request===edge)return;
  edge=request;
  if(before)void pages.previous();else void pages.next();
 }
 return {...pages,viewport};
}

export function ResourceList(p:{items:ResourceRow[];fitWidth?:boolean;browser?:boolean;tree:boolean;touch:boolean;display:ResourceDisplay;scope:string;label:string;busy:boolean;selected:string;
 viewport?:(rows:ResourceRow[],backward:boolean)=>void;
 select:(id:string)=>void;activate:(item:ResourceRow,toggle?:boolean)=>void;expandLabel:(open:boolean)=>string;menu:(item:ResourceRow,node:ViewRef)=>void;commands?:(item:ResourceRow)=>Item[]|undefined;locale?:Language;icon:(id:string,pixels:number)=>Promise<unknown>;bind:(cursor:ResourceCursor)=>void}){
 const bounds=signal({width:0,height:0}),offset=signal(0);
 const geometry=computed(()=>resourceGeometry(bounds().width,bounds().height,p.display,p.tree,p.tree&&p.touch,p.fitWidth?p.items.length:undefined));
 let scroll:ScrollRef;
 const nodes=new Map<string,ViewRef>(),pictures=resourcePictures();
 const scope=computed(()=>JSON.stringify([authorization(),p.scope]));
 const pixels=computed(()=>resourceIconPixels(geometry().size,pixelRatio()));
 effect(()=>pictures.retain(new Set(p.items.map(row=>resourceIdentity(scope(),row)))));
 function move(index:number){
  const row=p.items[index];if(!row)return;
  const g=geometry(),start=(g.column&&!g.horizontal?index%g.count:Math.floor(index/g.count))*g.step,end=start+g.step+g.gap;
  const position=Math.max(0,start<offset()?start:end>offset()+g.extent?end-g.extent:offset());
  scroll.scrollTo(g.horizontal?{x:position,animated:false}:{y:position,animated:false});
  offset.set(position);p.select(row.id);
  const current=scope();
  requestAnimationFrame(()=>{if(current===scope())nodes.get(row.id)?.focus();});
 }
 p.bind({focus:id=>nodes.get(id)?.focus(),reset:()=>{offset.set(0);scroll?.scrollTo({x:0,y:0,animated:false});}});
 const first=computed(()=>Math.max(0,Math.floor(offset()/geometry().step)-2));
 const visible=computed(()=>{
  const g=geometry(),start=first(),end=start+Math.ceil(g.extent/g.step)+5,items=p.items,current=scope();
  const entry=(row:ResourceRow,index:number)=>({row,index,key:JSON.stringify([current,row.id])});
  if(!g.column||g.horizontal)return items.slice(start*g.count,end*g.count).map((row,i)=>entry(row,start*g.count+i));
  const rows=[];
  for(let base=0;base<items.length;base+=g.count){
   for(let i=start;i<Math.min(end,g.count)&&base+i<items.length;i++)rows.push(entry(items[base+i],base+i));
  }
  return rows;
 });
 const length=computed(()=>(geometry().column&&!geometry().horizontal?Math.min(p.items.length,geometry().count):Math.ceil(p.items.length/geometry().count))*geometry().step+geometry().gap);
 let prior:ResourceRow[]=[],backward=false;
 const boundary=computed(()=>visible().map(entry=>entry.row));
 effect(()=>{
  const items=p.items,g=geometry();
  untracked(()=>{
   if(prior.length&&items.length&&g.step){
    const slot=Math.max(0,Math.floor(offset()/g.step))*g.count;
    const id=prior[slot]?.id,next=items.findIndex(row=>row.id===id);
    if(next>=0&&Math.floor(next/g.count)!==Math.floor(slot/g.count)){
     const to=Math.max(0,offset()+(Math.floor(next/g.count)-Math.floor(slot/g.count))*g.step);
     offset.set(to);
     scroll?.scrollTo(g.horizontal?{x:to,animated:false}:{y:to,animated:false});
    }
   }
   prior=items;
  });
 });
 effect(()=>{
  const rows=boundary(),busy=p.busy;
  if(busy||!rows.length)return;
  const frame=requestAnimationFrame(()=>{if(boundary()===rows&&!p.busy)p.viewport?.(rows,backward);});
  return ()=>cancelAnimationFrame(frame);
 });
 function Entry(entry:{row:ResourceRow;index:number}){
  const id=entry.row.id,selected=()=>p.selected===id;
  const identity=computed(()=>resourceIdentity(scope(),entry.row));
  const image=signal(untracked(()=>pictures.peek(identity(),pixels())));
  const hasImage=computed(()=>!!image()),display=pictures.bind(image.set);
  let node:ViewRef;
  cleanup(()=>{if(nodes.get(id)===node)nodes.delete(id);});
  effect(()=>{
   const name=identity(),size=pixels();
   return display(name,size,p.busy?undefined:async()=>{
    if(!nodes.has(id)||p.busy||name!==identity()||size!==pixels())return null;
    return p.icon(id,size);
   });
  });
  let held=false;
  const activate=()=>{if(!p.busy)p.activate(entry.row);};
  const menu=()=>{if(!p.busy){p.select(id);p.menu(entry.row,node);}};
  const commands=()=>p.commands?.(entry.row);
  const indent=()=>Math.min((entry.row.depth??0)*16,Math.max(0,bounds().width-96));
  const position=()=>{
   const g=geometry(),line=Math.floor(entry.index/g.count),slot=entry.index%g.count;
   return {top:g.gap+(g.column?slot:line)*(g.cellHeight+g.gap),left:g.gap+(g.column?line:slot)*(g.cellWidth+g.gap),width:g.cellWidth,height:g.cellHeight};
  };
  return <View class="absolute flex-row" style={{...position(),paddingLeft:p.tree?indent():0,backgroundColor:selected()?theme()["surface-selected"]:"transparent",borderRadius:p.tree?0:6}}>
   {p.tree&&<View class="items-center justify-center" role="button" accessibilityLabel={p.expandLabel(!!entry.row.expanded)} disabled={entry.row.expanded===undefined} focusVisibleStyle={ring()} onPress={()=>{if(!p.busy)p.activate(entry.row,true);}} style={{width:p.touch?44:18,minHeight:p.touch?44:24,alignSelf:"center"}}>
    <Icon name={entry.row.expanded?"reeflat-chevron-down":"reeflat-chevron-right"} size={14} color={entry.row.expanded===undefined?"transparent":theme()["text-muted"]}/>
   </View>}
   <Commands fill source="panel" locale={p.locale??"en"} items={()=>commands()??[]} opened={()=>p.select(id)} disabled={p.busy||!commands()}>
   <View ref={ref=>{node=ref;nodes.set(id,ref);}} role="button" accessibilityLabel={entry.row.title} focusable onFocus={()=>p.select(id)} focusVisibleStyle={{...ring(),outlineOffset:p.tree?-2:2}} hoverStyle={{backgroundColor:theme()["row-hover-bg"]}}
    style={{flex:1,flexDirection:p.tree?"row":"column",alignItems:"center",padding:p.tree?0:4,paddingHorizontal:4,gap:p.tree?4:6,borderWidth:p.tree?0:1,borderColor:selected()?theme().accent:"transparent",borderRadius:p.tree?0:6}}
    onTouchStartCapture={()=>held=false}
    onLongPress={commands()?undefined:()=>{if(p.touch){held=true;menu();}}}
    onPress={event=>{if(held||p.busy)return;node.focus();p.select(id);if(opensOnPress(entry.row,event.clickCount,p.touch&&!p.tree,!!p.browser))activate();}}
    onContextMenu={commands()?undefined:()=>{if(!held)menu();}} captureKeys={["ArrowLeft","ArrowRight","ArrowUp","ArrowDown","Home","End","Enter","shift+f10"]}
    onKeyDown={event=>{
     const key=event.key;
     if(!commands()&&(key==="F10"||key==="ContextMenu")){if(key==="ContextMenu"||event.modifiers.shift)menu();return;}
     if(key==="Enter"){activate();return;}
     if(!key.startsWith("Arrow")&&key!=="Home"&&key!=="End")return;
     if(p.tree&&(key==="ArrowRight"||key==="ArrowLeft")){
      if(entry.row.expanded===(key==="ArrowLeft"))activate();
      else if(key==="ArrowLeft")move(p.items.findIndex(item=>item.id===id.split("/").slice(0,-1).join("/")));
      else if(entry.row.expanded&&(p.items[entry.index+1]?.depth??0)>(entry.row.depth??0))move(entry.index+1);
      return;
     }
     move(adjacent(key,entry.index,p.items.length,geometry().count,geometry().column));
    }}>
    {hasImage()?<Image src={image()!} style={{width:geometry().size,aspectRatio:1}}/>:<Icon name={entry.row.kind==="directory"?"reeflat-files":entry.row.kind==="file"?"reeflat-notes":entry.row.kind==="link"?"reeflat-link":"reeflat-launcher"} size={geometry().size} color={theme()["text-muted"]}/>}
    <Text style={{numberOfLines:p.tree?1:2,textOverflow:"ellipsis",fontSize:12.133,lineHeight:18.2,color:p.tree&&selected()?theme().accent:theme().text,textAlign:p.tree?"left":"center",flexShrink:1}}>{entry.row.title}</Text>
   </View></Commands>
  </View>;
 }
 return <Scroll smoothWheel class="flex-1" accessibilityLabel={p.label} horizontal={geometry().horizontal} ref={ref=>scroll=ref} onLayout={event=>bounds.set(event.bounds.size)} onScroll={event=>{const to=geometry().horizontal?event.offset.x:event.offset.y;if(to!==offset())backward=to<offset();offset.set(to);}}>
  <View style={{width:geometry().horizontal?length():"100%",height:geometry().horizontal?"100%":length()}}>
   <Each of={visible()} key={entry=>entry.key}>{entry=><Entry row={entry().row} index={entry().index}/>}</Each>
  </View>
 </Scroll>;
}
