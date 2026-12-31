import {FormOutlet} from "./FormRequests";
import {cleanup,host,mount,signal,View} from "nsh";
import {Board} from "./Canvas";
import {ResourceList,type ResourceRow} from "./ResourceControls";
import {resourceDisplay} from "./shared-controls";
import {authorization,type Workbench} from "./workbench";

function Witness(){
 if(host.params.icons){
  const items=signal<ResourceRow[]>(host.params.scroll?
   Array.from({length:64},(_,index)=>({id:String(index),title:"File "+index,kind:"file" as const})):
   [{id:"a",title:"Alpha",kind:"file"},{id:"b",title:"Beta",kind:"file"}]);
  const scope=signal("1");
  cleanup(host.on("reverse",()=>items.set([...items()].reverse())));
  cleanup(host.on("revision",value=>scope.set(String(value))));
  cleanup(host.on("access",()=>authorization.update(value=>value+1)));
  return <ResourceList items={items()} tree={false} touch={false} label="Files" display={resourceDisplay()} scope={scope()} busy={false} selected=""
   select={()=>{}} activate={()=>{}} expandLabel={()=>""} menu={()=>{}} bind={()=>{}}
   icon={async(id,pixels)=>{host.post("ready",{id,pixels});return null;}}/>;
 }
 const title={zh:"日历",en:"Calendar"};
 const current:Workbench={
  context:host.params.pair?"pair":"session",state:"one",activeWorkspaceId:"w",selectionState:"one",workspaces:[{id:"w",name:"Board"}],
  panels:(host.params.many?Array.from({length:17},(_,index)=>String(index)):host.params.pair?["p","q"]:["p"]).map(panelId=>({workspaceId:"w",panelId,moduleKey:"calendar",viewKey:"main"})),
  preferences:{id:null,revision:1,globalThemeKey:"",workspaceSidebarVisible:false,panelHeadersVisible:true}
 };
 const narrow=signal(false);
 cleanup(host.on("narrow",value=>narrow.set(!!value)));
 return <View class="flex-1">
 <View class="absolute" style={{left:0,top:0,right:narrow()?undefined:0,bottom:narrow()?undefined:0,width:narrow()?160:undefined,height:narrow()?184:undefined}}>
 <Board workspaceId="w" visible entering={false} mounted={()=>{}} locale="en" current={current}
  plugins={[{key:"calendar",name:title,installed:true,bundled:true,enabled:true,registered:true,trustedBuiltin:true,views:[{key:"main",hosts:["desktopCanvas"],title:{zh:"月份",en:"Month"}}]}]}
  top={0} settings={()=>{}} edit setEdit={()=>{}} attach={()=>{}} change={async fields=>{host.post("ready",fields);}}/>
 </View>
 <FormOutlet/>
 </View>;
}
mount(Witness);
