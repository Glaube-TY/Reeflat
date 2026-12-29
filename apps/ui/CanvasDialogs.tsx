import {Scroll,Text,View,windowSize,signal} from "nsh";
import {appearanceTokens as theme} from "./native-appearance";
import {layers,presentLayer} from "./LayerHost";
import {Button,confirmAction} from "./ShellControls";
import type {Geometry} from "./layout";
import {readWorkbench,type Locale,type Workbench} from "./workbench";

type Entry={panelId:string;name:string};
type Options={locale:Locale;top:number};

function dialog(props:Options,title:string,body:()=>import("nsh/jsx-runtime").JSX.Element){
 const close=()=>layers.dismiss("programmatic");
 presentLayer({key:"canvas-management",kind:"modal",placement:"center",titlebar:props.top,content:()=>
  <View testID="canvas-management" style={{width:Math.min(440,windowSize().width-24),padding:16,gap:12,borderRadius:parseFloat(theme()["dialog-radius"]),borderWidth:1,borderColor:theme().border,backgroundColor:theme()["dialog-bg"]}}>
   <View class="flex-row items-center" style={{gap:8}}>
    <Text style={{flex:1,color:theme().text,fontSize:16,fontWeight:600}}>{title}</Text>
    <Button variant="icon" icon="reeflat-close" label={props.locale==="zh"?"关闭":"Close"} press={close}/>
   </View>
   <Scroll style={{maxHeight:Math.max(48,windowSize().height-props.top-128)}}>{body()}</Scroll>
  </View>});
}
async function accept(action:()=>unknown){
 if(await layers.dismiss("programmatic"))await action();
}
export function noSpace(props:Options,edit:()=>void,create?:()=>void){
 const zh=props.locale==="zh";
 dialog(props,zh?"画布空间不足":"Not enough space",()=><View style={{gap:16}}>
  <Text style={{fontSize:14,color:theme().text}}>{zh?"放不下了。请缩小组件，或新建工作区。":"No room. Shrink a component or create a workspace."}</Text>
  <View class="flex-row flex-wrap justify-end" style={{gap:8}}>
   <Button label={zh?"编辑工作台":"Edit workbench"} press={()=>accept(edit)}/>
   {create&&<Button variant="primary" label={zh?"新建工作区":"New workspace"} press={()=>accept(create)}/>}
  </View>
 </View>);
}
export function previewTiles(props:Options,boxes:Geometry[],apply:()=>Promise<void>){
 const zh=props.locale==="zh";
 dialog(props,zh?"预览平铺":"Preview tiles",()=><View style={{gap:12}}>
  <View style={{height:132,backgroundColor:theme().canvas}}>
   {boxes.map(box=><View class="absolute" style={{left:`${box.x*100}%`,top:`${box.y*100}%`,width:`${box.width*100}%`,height:`${box.height*100}%`,padding:2}}>
    <View class="flex-1" style={{borderRadius:4,backgroundColor:theme().accent}}/>
   </View>)}
  </View>
  <Button variant="primary" label={zh?"确认平铺":"Apply tiles"} press={()=>accept(apply)}/>
 </View>);
}
export function manageOverflow(props:Options,entries:()=>Entry[],initial:Workbench,workspaceId:string,locate:(id:string)=>void,move:(id:string,target:string)=>Promise<void>,remove:(id:string)=>Promise<void>){
 const zh=props.locale==="zh",moving=signal("");
 const page=signal(initial),targets=()=>page().workspaces.filter(row=>row.id!==workspaceId);
 async function browse(cursor:string){
  const before=page(),next=await readWorkbench({cursor});
  if(next.context!==initial.context||next.state!==initial.state||next.selectionState!==initial.selectionState)throw Error("conflict");
  if(page()===before)page.set(next);
 }
 dialog(props,zh?"管理未显示的组件":"Manage hidden components",()=><View style={{gap:8}}>
  {entries().map((entry,index)=><View style={{gap:8,padding:10,backgroundColor:theme().canvas,borderRadius:8}}>
   <Text style={{fontSize:14,color:theme().text,fontWeight:500}}>{index+1} · {entry.name}</Text>
   <View class="flex-row flex-wrap" style={{gap:6}}>
    <Button label={zh?"定位":"Locate"} press={()=>accept(()=>locate(entry.panelId))}/>
    <Button label={zh?"移动到":"Move to"} disabled={!targets().length&&!page().previousCursor&&!page().nextCursor} selected={entry.panelId===moving()} press={()=>moving.set(moving()===entry.panelId?"":entry.panelId)}/>
    <Button label={zh?"移除":"Remove"} variant="text" press={()=>accept(()=>confirmAction(props.locale,zh?"移除此组件，保留插件和业务数据。":"Remove this component and keep its data?",zh?"移除":"Remove",()=>remove(entry.panelId)))}/>
   </View>
   {moving()===entry.panelId&&<View style={{gap:4}}>
    {!!page().previousCursor&&<Button variant="text" label={zh?"上一组":"Previous"} press={()=>browse(page().previousCursor!)}/>}
    {targets().map(target=><Button label={target.name} press={()=>accept(()=>move(entry.panelId,target.id))}/>)}
    {!!page().nextCursor&&<Button variant="text" label={zh?"下一组":"Next"} press={()=>browse(page().nextCursor!)}/>}
   </View>}
  </View>)}
 </View>);
}
