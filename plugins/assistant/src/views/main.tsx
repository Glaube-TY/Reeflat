import {Text} from "nsh";
import type {ViewProps} from "../../../../apps/ui/PluginView";
import {AssistantChat} from "../AssistantChat";

export function AssistantView(props:ViewProps){
 const nav=props.assistant;
 if(!nav)return <Text role="status">{props.locale==="zh"?"助理对话暂不可用":"Assistant chat unavailable"}</Text>;
 let leave=async()=>true,ready=()=>false;
 props.session.bind(async()=>{},()=>leave(),undefined,()=>ready());
 return <AssistantChat loading={props.session.loading} locale={props.locale} navigation={{...nav,openPanel:undefined}} visible={()=>!!props.visible&&!!props.active} writable={()=>props.available&&!props.readOnly&&!!props.active&&!!props.visible} guard={(action,canLeave)=>{leave=action;ready=canLeave;}}/>;
}
