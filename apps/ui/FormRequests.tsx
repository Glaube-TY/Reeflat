import {signal,Scroll,View,windowSize,type Signal,type ViewRef} from "nsh";
import {Dialog,Popover,Sheet} from "nsh/base";
import type {JSX} from "nsh/jsx-runtime";
import {appearanceTokens as theme} from "./native-appearance";

export type FormRequest={
 key:string;
 ready?:()=>boolean;
 sheet?:"bottom"|"left"|"right";
 anchor?:ViewRef;
 side?:"bottom"|"right"|"top";
 titlebar?:number;
 initialFocus?:()=>void;
 returnFocus?:()=>void;
 closed?:()=>void;
 beforeClose?:(reason:"escape"|"outside"|"programmatic")=>boolean|Promise<boolean>;
 content:()=>JSX.Element;
};
type RequestSlot=Signal<{request:FormRequest;child:RequestSlot}|undefined>;
const primary:RequestSlot=signal();
const closing=new WeakSet<FormRequest>();

function findRequest(matches:(request:FormRequest)=>boolean){
 let slot=primary;
 while(slot()){
  const {request,child}=slot()!;
  if(matches(request))break;
  slot=child;
 }
 return slot;
}
export const requestOpen=(key:string)=>!!findRequest(item=>item.key===key)();
export const pendingForm=(prefix:string)=>!!findRequest(item=>item.key.startsWith(prefix))();
export function activeRequest(){
 let current=primary();
 while(current?.child())current=current.child();
 return current?.request;
}
export function showForm(request:FormRequest){
 const slot=findRequest(item=>item.key===request.key);
 if(!slot())slot.set({request,child:signal()});
}
export async function closeForm(request=activeRequest(),reason:"escape"|"outside"|"programmatic"="programmatic"){
 if(!request||closing.has(request)||activeRequest()!==request)return false;
 closing.add(request);
 try{
  if(await request.beforeClose?.(reason)===false||activeRequest()!==request)return false;
  const slot=findRequest(item=>item===request);
  slot.set(undefined);
  request.closed?.();
  request.returnFocus?.();
  return true;
 }finally{closing.delete(request);}
}
type FormOutletProps={feedback?:()=>JSX.Element;modalParent?:boolean};
export function FormOutlet(props:FormOutletProps&{slot?:RequestSlot}){
 const slot=props.slot??primary;
 return <>{slot()&&(slot()!.request.ready?.()??true)?<Presentation request={slot()!.request} child={slot()!.child} feedback={props.feedback} modalParent={props.modalParent}/>:props.feedback?.()}</>;
}
function Presentation(props:FormOutletProps&{request:FormRequest;child:RequestSlot}){
 const request=props.request;
 const backdrop=()=>({backgroundColor:props.modalParent?"transparent":theme()["dialog-backdrop"],top:request.titlebar??0});
 const content=()=> <>{request.content()}<FormOutlet slot={props.child} feedback={props.feedback} modalParent={props.modalParent||!request.anchor}/></>;
 const cancel=()=>void closeForm(request,"escape");
 if(request.anchor)return <Popover testID={request.key} open anchor={request.anchor} placement={request.side??"bottom"} offset={4} margin={8}
  popupStyle={{borderRadius:parseFloat(theme()["popover-radius"]),boxShadow:theme()["popover-shadow"]}}
  onOpen={request.initialFocus} onOpenChange={event=>{if(!event.open)void closeForm(request,event.reason==="cancel"?"escape":"outside");}}>{content()}</Popover>;
 if(request.sheet)return <Sheet open side={request.sheet} testID={request.key} grabber={false}
  backdropStyle={backdrop()} popupStyle={{paddingTop:(request.titlebar??0)+(request.sheet==="left"?8:0),backgroundColor:theme()["dialog-bg"]}}
  onOpen={request.initialFocus} onOpenChange={event=>{if(!event.open)void closeForm(request,event.reason==="cancel"?"escape":"outside");}}>{content()}</Sheet>;
 return <Dialog testID={request.key} style={{height:"100%",alignItems:"center",justifyContent:"center",paddingTop:request.titlebar??0,pointerEvents:"box-none"}} animation="fade" backdropTestID="dialog-backdrop" backdropStyle={backdrop()}
  closeOnEscape={false} closeOnBackdropPress={false} closeOnSwipe={false} onCancel={cancel}
  onOpen={request.initialFocus} autoFocus={!request.initialFocus}>{content()}</Dialog>;
}
export function showChoices(anchor:ViewRef,key:string,width:number,render:(close:()=>void)=>JSX.Element){
 const request:FormRequest={key,anchor,returnFocus:()=>anchor.focus(),content:()=>
  <Scroll smoothWheel style={{width:Math.min(width,windowSize().width-16),maxHeight:windowSize().height*.7,borderWidth:1,borderColor:theme().border,borderRadius:10,backgroundColor:theme()["popover-bg"]}}>
   <View style={{padding:10,gap:4}}>{render(()=>void closeForm(request))}</View>
  </Scroll>};
 showForm(request);
}
