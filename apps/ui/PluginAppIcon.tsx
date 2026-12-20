import {View,Image,signal,cleanup} from "nsh";
import {Icon} from "./ShellControls";
import {appearanceTokens as theme} from "./native-appearance";
import {invoke,type Plugin} from "./workbench";

type IconRow=Pick<Plugin,"key"|"appIcon"|"context"|"installationId"|"revision">;
export function PluginAppIcon(props:{row:IconRow;size?:number;fallback?:string}){
 const {key,context,installationId,revision,appIcon}=props.row;
 const size=props.size??40;
 const source=signal("");
 let active=true;
 cleanup(()=>{active=false;});
 if(appIcon)void invoke<{base64:string;mime:string}>("platform.plugins.resources.read",{key,context,installationId,installationRevision:revision,path:appIcon}).then(icon=>{
  if(active&&/^image\/(png|webp|jpeg|svg\+xml)$/.test(icon.mime))source.set("data:"+icon.mime+";base64,"+icon.base64);
 }).catch(()=>{});
 return <View style={{width:size,height:size,alignItems:"center",justifyContent:"center",backgroundColor:theme().surface,borderRadius:size===46?14:size/4,overflow:"hidden"}}>
 {source()?<Image src={source()} style={{width:size,height:size}}/>:<Icon name={props.fallback??(key==="welcome"?"reeflat-logo":"reeflat-component")} color={theme().accent} size={Math.min(22,size*.7)}/>}
 </View>;
}
