import {View,Image,signal,cleanup} from "nsh";
import {Icon} from "./ShellControls";
import {appearanceTokens as theme} from "./native-appearance";
import type {Plugin} from "./workbench";
import {readAppIcon} from "./theme-resources";

type IconRow=Pick<Plugin,"key"|"appIcon"|"context"|"installationId"|"revision">;
export function PluginAppIcon(props:{row:IconRow;size?:number;fallback?:string}){
 const {key,context,installationId,revision,appIcon}=props.row;
 const size=props.size??40;
 const source=signal("");
 let active=true;
 cleanup(()=>{active=false;});
 if(appIcon&&context&&installationId&&revision!==undefined)void readAppIcon({key,context,installationId,revision},appIcon,()=>active).then(icon=>{
  if(active)source.set(icon.url);
 }).catch(()=>{});
 return <View style={{width:size,height:size,alignItems:"center",justifyContent:"center",backgroundColor:theme().surface,borderRadius:size===46?14:size/4,overflow:"hidden"}}>
 {source()?<Image src={source()} style={{width:size,height:size}}/>:<Icon name={props.fallback??(key==="welcome"?"reeflat-logo":"reeflat-component")} color={theme().accent} size={Math.min(22,size*.7)}/>}
 </View>;
}
