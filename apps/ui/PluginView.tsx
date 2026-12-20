import type {JSX} from "nsh/jsx-runtime";
import {Text,signal,cleanup} from "nsh";
import {Welcome} from "../../plugins/welcome/src/views/main";
import {appearanceTokens as theme} from "./native-appearance";
import {translate,type Language} from "./language";
import {registerViewSession,type Surface,type Reach,type Destination,type ViewSession} from "./view-host";

type ViewProps={locale:Language;surface:()=>Surface;session:ViewSession;components:()=>void;options?:Record<string,string>};
const registry=new Map<string,(props:ViewProps)=>JSX.Element>([
 ["welcome/main",p=><Welcome locale={p.locale} components={p.components} create={async moduleKey=>{await p.session.reach({moduleKey,viewKey:"main",create:true});}}/>]
]);
export function hasView(target:Destination){
 return registry.has(target.moduleKey+"/"+target.viewKey);
}
export function PluginView(p:{initial?:Surface;locale:Language;reach:Reach;components:()=>void;titlebar?:number;options?:Record<string,string>}){
 const initial=p.initial;
 function unavailable(){return <Text role="status" style={{marginTop:14,textAlign:"center",fontSize:14,color:theme()["text-secondary"]}}>{translate(p.locale,"workbench.theComponentIsUnavailable")}</Text>;}
 if(!initial||!initial.trustedBuiltin)return unavailable();
 const surface=signal({...initial});
 const session=registerViewSession(initial,p.locale,p.titlebar??0,p.reach,surface.set);
 cleanup(()=>session.close());
 const render=registry.get(initial.moduleKey+"/"+initial.viewKey);
 if(!render)return unavailable();
 return render({locale:p.locale,surface,session,components:p.components,options:p.options});
}
