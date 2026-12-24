import {AssistantView} from "../../plugins/assistant/src/views/main";
import {LauncherView} from "../../plugins/launcher/src/views/main";
import {FilesView} from "../../plugins/files/src/views/main";
import {CalendarView} from "../../plugins/calendar/src/views/main";
import {AccountingView} from "../../plugins/accounting/src/views/main";
import {JournalView} from "../../plugins/journal/src/views/main";
import {CapsulesView} from "../../plugins/capsules/src/views/main";
import {TasksView} from "../../plugins/tasks/src/views/main";
import {TodayTasks} from "../../plugins/tasks/src/views/today";
import type {JSX} from "nsh/jsx-runtime";
import {Text,signal,effect,cleanup,computed,untracked,type Signal} from "nsh";
import {Welcome} from "../../plugins/welcome/src/views/main";
import {NotesView} from "../../plugins/notes/src/views/main";
import {RecentNotes} from "../../plugins/notes/src/views/recent";
import {FavoriteNotes} from "../../plugins/notes/src/views/favorites";
import {TopicNotes} from "../../plugins/notes/src/views/topic";
import type {Item} from "./ShellControls";
import {appearanceTokens as theme} from "./native-appearance";
import {translate,type Language} from "./language";
import {ViewOwner,registerViewSession,type Surface,type Reach,type Destination,type ViewSession} from "./view-host";

type Context={locale:Language;assistant?:import("./assistant").AssistantNavigation;app?:import("./workbench").Plugin;components:()=>void;options?:Record<string,string>;visible?:boolean;active?:boolean;panelHeadersVisible?:boolean;workspaceMenu?:()=>Item[];bentoSize?:"S"|"W";returnFromDetail?:()=>Promise<void>};
export type ViewProps=Context&{surface:()=>Surface;session:ViewSession;available:boolean;readOnly:boolean;contentRevision:number;openPrimary?:()=>Promise<void>;syncPolicy?:"local"|"hub-authoritative"};
const registry=new Map<string,(props:ViewProps)=>JSX.Element>([
 ["assistant/main",AssistantView],
 ["files/main",FilesView],["launcher/main",LauncherView],
 ["calendar/main",CalendarView],
 ["accounting/main",AccountingView],
 ["journal/main",JournalView],["capsules/main",CapsulesView],
 ["tasks/main",TasksView],["tasks/today",TodayTasks],
 ["notes/main",NotesView],["notes/recent",RecentNotes],["notes/favorites",FavoriteNotes],["notes/topic",TopicNotes],
 ["welcome/main",p=><Welcome locale={p.locale} components={p.components} create={async moduleKey=>{await p.session.reach({moduleKey,viewKey:"main",create:true});}}/>]
]);
export function hasView(target:Destination){
 return registry.has(target.moduleKey+"/"+target.viewKey);
}
export function viewSequence<T>(view:(item:T)=>JSX.Element){
 type Entry={item:T;next:Signal<Entry|undefined>};
 const head=signal<Entry|undefined>(undefined);
 let tail=head;
 function append(item:T){
  const slot=tail;
  tail=signal<Entry|undefined>(undefined);
  slot.set({item,next:tail});
 }
 type Cell=()=>{element:JSX.Element;next:Cell}|undefined;
 function cell(slot:Signal<Entry|undefined>):Cell{
  return computed(()=>{
   const entry=slot();
   return entry&&untracked(()=>({element:view(entry.item),next:cell(entry.next)}));
  });
 }
 const first=cell(head);
 function render(){
  const nodes:JSX.Element[]=[];
  for(let row=first();row;row=row.next())nodes.push(row.element);
  return nodes;
 }
 return {append,render};
}
export function PluginView(p:Context&{initial?:Surface;reach:Reach;titlebar?:number}){
 const initial=p.initial;
 function unavailable(){return <Text role="status" style={{marginTop:14,textAlign:"center",fontSize:14,color:theme()["text-secondary"]}}>{translate(p.locale,"workbench.theComponentIsUnavailable")}</Text>;}
 if(!initial||!initial.trustedBuiltin)return unavailable();
 const surface=signal({...initial});
 const session=registerViewSession(initial,p.locale,p.titlebar??0,p.reach,surface.set);
 cleanup(()=>session.close());
 const visible=computed(()=>{
  const shown=p.visible!==false;
  session.visible(shown);
  return shown;
 });
 effect(()=>{visible();});
 const active=computed(()=>visible()&&p.active!==false);
 const render=registry.get(initial.moduleKey+"/"+initial.viewKey);
 if(!render)return unavailable();
 const lease=computed(()=>surface().trustedBuiltin?JSON.stringify([surface().sessionId,surface().generation,surface().viewScope,surface().accessGeneration,surface().readOnly]):"");
 const content=()=>render({surface,session,components:p.components,get options(){return p.options;},get locale(){return p.locale;},
  get visible(){return visible();},get active(){return active();},get available(){return surface().trustedBuiltin;},
  get readOnly(){return surface().readOnly;},get contentRevision(){return surface().contentRevision;},
  get panelHeadersVisible(){return p.panelHeadersVisible;},get bentoSize(){return p.bentoSize;},app:p.app,workspaceMenu:p.workspaceMenu,
  assistant:p.assistant,returnFromDetail:p.returnFromDetail,openPrimary:initial.mount==="mobileBento"?async()=>{await p.reach({moduleKey:initial.moduleKey,viewKey:"main"});}:undefined});
 return <ViewOwner.Provider value={session}>{lease()?untracked(content):unavailable()}</ViewOwner.Provider>;
}
