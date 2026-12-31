import {cleanup,signal,View,windowSize,type ViewRef} from "nsh";
import {HoverCard} from "nsh/base";
import type {JSX} from "nsh/jsx-runtime";
import {appearanceTokens as theme} from "./native-appearance";
import type {ViewSession} from "./view-host";
import {activeRequest,showForm,closeForm,type FormRequest} from "./FormRequests";

export type PreviewProtection=(guard:()=>Promise<boolean>)=>void;

export function documentPreview<T>(session:Pick<ViewSession,"protect">,render:(target:T,protect:PreviewProtection)=>JSX.Element){
 const current=signal<T>();
 let guard:(()=>Promise<boolean>)|undefined;
 let linked:FormRequest|undefined;
 let intent=0;
 const margin=12;
 const content=(target:T)=><View style={{width:Math.max(0,Math.min(448,windowSize().width-2*margin)),maxHeight:Math.min(416,windowSize().height*.7),backgroundColor:theme().surface,borderRadius:10,borderWidth:1,borderColor:theme()["border-soft"],overflow:"hidden"}}>
  {render(target,save=>guard=save)}
 </View>;
 async function dismiss(){
  if(linked)return closeForm(linked);
  const target=current();
  if(target===undefined)return true;
  if(guard&&!await guard()||current()!==target)return false;
  guard=undefined;
  current.set(undefined);
  return true;
 }
 cleanup(session.protect(dismiss,()=>current()===undefined&&!linked));
 function card(target:T,trigger:JSX.Element){
  async function change(open:boolean){
   const ticket=++intent;
   if(!open){if(current()===target)await dismiss();return;}
   if(!activeRequest()&&await dismiss()&&ticket===intent)current.set(target);
  }
  return <HoverCard placement="right" margin={margin} open={current()===target} openDelay={300} trigger={trigger}
    onOpenChange={event=>void change(event.open)} popupStyle={{borderRadius:10,boxShadow:theme()["popover-shadow"]}}>
    {current()===target&&content(target)}
   </HoverCard>;
 }
 async function inspect(target:T,anchor:ViewRef){
  const ticket=++intent;
  if(!await dismiss()||ticket!==intent||activeRequest())return;
  linked={key:"document-preview",anchor,side:"right",content:()=>content(target),
   beforeClose:async()=>!guard||await guard(),returnFocus:()=>{linked=undefined;guard=undefined;}};
  showForm(linked);
 }
 cleanup(()=>{intent++;if(linked)void dismiss();});
 return {card,inspect,dismiss};
}
