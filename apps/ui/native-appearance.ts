import {colorScheme, effect, host, signal} from "nsh";
import {defaultTheme, resolveTokens, themeSession, type Mode, type PreferenceStore, type ThemePackage} from "./appearance";
import {icons as builtinIcons} from "./icons";
import {preferredLanguage, type LanguagePreference} from "./language";

const fallback = { light:resolveTokens("system","light"), dark:resolveTokens("system","dark") };
export function localMode(value:unknown):Mode{
 return value==="light"||value==="dark"?value:"system";
}
export const startupMode=localMode(host.params.appearanceMode);
const variant=(mode:Mode)=>mode==="system"?colorScheme()==="dark"?"dark":"light":mode;
type Snapshot = Parameters<Parameters<typeof themeSession>[0]>[0];
const visible = signal<Snapshot | null>(null);
const ownership = signal(0);
export const appearanceTokens = () => visible()?.tokens ?? fallback[variant(startupMode)];
export const semanticIcons = () => visible()?.icons ?? builtinIcons;

export function opaqueCanvas(value:string,base:string){
 if(!/^#[\da-f]{6}$/i.test(base))return fallback.light.canvas;
 if(!/^#(?:[\da-f]{3,4}|[\da-f]{6}|[\da-f]{8})$/i.test(value))return base;
 const hex=value.length<=5?value.slice(1).replace(/./g,"$&$&"):value.slice(1);
 if(hex.length===6)return "#"+hex;
 const alpha=parseInt(hex.slice(6),16);
 return "#"+[0,2,4].map(index=>{
  const source=parseInt(hex.slice(index,index+2),16);
  const background=parseInt(base.slice(index+1,index+3),16);
  return Math.round((source*alpha+background*(255-alpha))/255).toString(16).padStart(2,"0");
 }).join("");
}
export const windowCanvas=(mode:Mode)=>opaqueCanvas(appearanceTokens().canvas,fallback[variant(mode)].canvas);

export type AppearanceSeed={theme?:string;language?:LanguagePreference;systemLanguage?:string;mode?:string;safe?:boolean};
export function hostAppearanceStore(seed:()=>AppearanceSeed,writeShared?:(theme:string)=>Promise<void>):PreferenceStore{
 return {
  async read(scope,key){
   const current=seed();
   if(scope==="shared")return key==="globalThemeKey"?current.theme:undefined;
   if(key==="reeflat.appearanceMode")return current.mode;
   if(key==="language")return current.language;
  },
  async write(scope,key,value){
   if(scope==="shared"){
    if(key!=="globalThemeKey"||!writeShared)throw Error("appearance_settings_unavailable");
    return writeShared(value);
   }
   if(await host.call<string>("appearance.preference",JSON.stringify({key,value}))!==value)throw Error("appearance_save_failed");
  }
 };
}

export function attachAppearance(options:{
 store:PreferenceStore;
 source:()=>string;
 packages:()=>readonly ThemePackage[];
 safe:()=>boolean;
 active?:()=>boolean;
 sharedTheme?:()=>string|undefined;
 locales:()=>readonly string[];
}) {
 const selection=signal({theme:defaultTheme,mode:startupMode,preference:"system" as LanguagePreference});
 const generation=ownership()+1;
 ownership.set(generation);
 let active=true,read=0,visibility=0;
 let writes=Promise.resolve();
 const current=()=>active&&ownership()===generation;
 const apply=themeSession(snapshot=>{if(current())visible.set(snapshot);});
 effect(()=>{
  const source=options.source(),ticket=++read;
  void Promise.all([options.store.read("shared","globalThemeKey"),options.store.read(source,"reeflat.appearanceMode"),options.store.read(source,"language")]).then(([theme,mode,language])=>{
   if(!current()||ticket!==read)return;
   selection.set({theme:theme??defaultTheme,mode:localMode(mode),preference:language==="zh"||language==="en"?language:"system"});
  }).catch(()=>{});
 });
 effect(()=>{
  if(options.active&&!options.active()){visibility++;return;}
  const ticket=visibility;
  const {theme,mode}=selection();
  const key=options.sharedTheme?.()||theme;
  if(current())void apply(key,options.packages(),mode,colorScheme()==="dark"?"dark":"light",options.safe(),()=>ticket===visibility&&current());
 });
 function persist(key:"theme"|"mode"|"preference",value:string){
  const source=options.source();
  read++;
  const stored=key==="theme"?"globalThemeKey":key==="mode"?"reeflat.appearanceMode":"language";
  const commit=async()=>{
   if(!current()||source!==options.source())return;
   await options.store.write(key==="theme"?"shared":source,stored,value);
   if(current()&&source===options.source())selection.set({...selection(),[key]:value});
  };
  const next=writes.then(commit);
  writes=next.catch(()=>{});
  return next;
 }
 return {
  preference:()=>selection().preference,
  mode:()=>selection().mode,
  theme:()=>options.sharedTheme?.()||selection().theme,
  language:()=>preferredLanguage(selection().preference,options.locales()),
  writeMode:(next:Mode)=>persist("mode",next),
  writeLanguage:(next:LanguagePreference)=>persist("preference",next),
  writeTheme:(next:string)=>persist("theme",next),
  dispose(){active=false;read++;if(ownership()===generation)visible.set(null);},
 };
}
