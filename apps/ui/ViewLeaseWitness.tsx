import {cleanup,mount,signal,Text,View} from "nsh";
import {Input} from "./FormControls";
import {viewSequence} from "./PluginView";
import {connectView,type Surface} from "./view-host";

function ViewLeaseWitness(){
 const routes=viewSequence<Surface>(render),closed=signal(0);
 let created=0,count=0;
 function append(mount:Surface["mount"]){
  const index=count++;
  routes.append({surfaceId:"view"+index,sessionId:"session"+index,generation:index,moduleKey:index?"tasks":"notes",viewKey:"main",mount,dialogRequestId:index?undefined:"draft",contentRevision:0,readOnly:false,trustedBuiltin:true});
 }
 function render(surface:Surface){
  const session=connectView(surface,"zh",0,async()=>surface,()=>{});
  const instance=++created;
  const draft=signal("");
  cleanup(()=>{session.close();closed.update(count=>count+1);});
  return <View>
   <Text>{session.surface().surfaceId+"#"+instance}</Text>
   {surface.dialogRequestId&&<><Input testID="title" value={draft()} onChange={({value})=>draft.set(value)} style={{height:40,width:240}}/><Text>{surface.dialogRequestId+"="+draft()}</Text></>}
  </View>;
 }
 return <View>
  <View testID="desktop" onPress={()=>append("desktop")}><Text>面板</Text></View>
  <View testID="mobile" onPress={()=>append("mobilePrimary")}><Text>路由</Text></View>
  <Text>{"closed="+closed()}</Text>
  {routes.render()}
 </View>;
}
mount(ViewLeaseWitness);
