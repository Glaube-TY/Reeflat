import {signal} from "nsh";
import type {HostSeed} from "./Startup";

type Coverage={state:"none"|"term_active"|"term_expired"|"permanent";endsAt:string|null};
type Purchase={checkoutId:string;paymentStatus:"paid"|"refunded"|"review_required"|null;grantStatus:"pending"|"granted"|"revoked"|null};
export type Order=Purchase&{accountId:string;revision:number;state:"reconciling"|"pending_action"|"confirmed"|"closed"|"expired"|"review_required";coverage:Coverage;expiresAt:string|null;serverTime:string;nextCheckAfter:number|null};
type Started=Order&{action?:{ticketExpiresAt?:string;qrPngBase64?:string}};
type Pending={requestId:string;checkoutId?:string;offerRevision:string};
export type Offer={accountId:string;coverage:Coverage;offerRevision:string|null;channels:{channelId:string}[];activeIntent:Order|null;pendingRequest?:Pending|null;recentPurchase?:Purchase|null};
type Request=<T>(op:string,fields?:object)=>Promise<T>;
export function checkoutChannel(seed:HostSeed){
 if(seed.browser)return /^https:\/\/[^/?#@\s]+$/.test(seed.origin??"")?"qr":"restricted";
 return seed.android?"browser":seed.desktop?"qr":"restricted";
}
export function purchaseState(order:Purchase&{state?:Order["state"]}){
 if(order.state==="review_required"||order.paymentStatus==="review_required")return "review";
 if(order.paymentStatus==="paid"&&order.grantStatus!=="granted")return "granting";
 if(order.state==="confirmed"&&order.grantStatus==="granted")return "granted";
 return order.state??"reconciling";
}
export function checkoutSession(channel:ReturnType<typeof checkoutChannel>,request:Request,launch:(id:string)=>Promise<unknown>,refresh:()=>Promise<void>){
 const offer=signal<Offer|null>(null),order=signal<Order|null>(null),pending=signal<Pending|null>(null);
 const qr=signal(""),busy=signal(false),seconds=signal(0),opened=signal(false),problem=signal("");
 let owner="",epoch=0,foreground=true,deadline=0,notified=false,awaiting=false,recheck=false;
 let poll:ReturnType<typeof setTimeout>|undefined,clock:ReturnType<typeof setInterval>|undefined;
 const coverage=()=>offer()?.coverage.state==="permanent"?offer()?.coverage:order()?.coverage??offer()?.coverage;
 const stage=()=>order()?purchaseState(order()!):pending()?"reconciling":undefined;
 const paid=()=>stage()==="granted"||coverage()?.state==="permanent";
 const available=()=>channel!=="restricted"&&!!offer()?.offerRevision&&offer()?.channels?.[0]?.channelId==="vibe_pay"&&!paid();
 const canBuy=()=>available()&&!order()&&!pending();
 const canContinue=()=>available()&&((stage()==="pending_action"&&seconds()>0&&!qr())||(!order()&&!!pending()&&problem()==="checkout_not_found"));
 function stop(){
  clearTimeout(poll);clearInterval(clock);poll=clock=undefined;
 }
 function tick(){
  seconds.set(Math.max(0,Math.ceil((deadline-Date.now())/1000)));
  if(!seconds()){stop();qr.set("");opened.set(false);}
 }
 function schedule(){
  stop();
  const current=order();
  if(!owner||!foreground||!current||paid()||stage()==="closed"||stage()==="expired")return;
  if(stage()==="pending_action"){
   tick();
   if(!seconds())return;
   clock=setInterval(tick,1000);
  }
  if(!busy()&&current.nextCheckAfter&&current.nextCheckAfter<=2147483)
   poll=setTimeout(()=>void run("status"),current.nextCheckAfter*1000);
 }
 async function notify(){
  if(notified)return;
  notified=true;
  await refresh();
 }
 function reset(){
  epoch++;owner="";stop();deadline=0;notified=awaiting=recheck=false;
  offer.set(null);pending.set(null);order.set(null);problem.set("");qr.set("");opened.set(false);seconds.set(0);busy.set(false);
 }
 function accept(next:Order,since:number){
  const prior=order();
  if(next.accountId!==owner||prior&&prior.checkoutId!==next.checkoutId)return false;
  if(prior&&prior.revision>next.revision)return false;
  order.set(next);
  deadline=next.expiresAt?since+Date.parse(next.expiresAt)-Date.parse(next.serverTime):0;
  if(stage()!=="pending_action"||paid()){qr.set("");opened.set(false);deadline=0;}
  tick();
  return true;
 }
 async function readOffer(ticket:number){
  const before=coverage()?.state,since=Date.now();
  const next=await request<Offer>("checkout.offer");
  if(ticket!==epoch||next.accountId!==owner)return;
  const active=next.activeIntent,recent=next.recentPurchase;
  offer.set(next);pending.set(next.pendingRequest??null);
  if(active){
   if(order()?.checkoutId!==active.checkoutId){order.set(null);qr.set("");opened.set(false);}
   accept(active,since);
  }else if(!order()&&recent&&["granting","review"].includes(purchaseState(recent))){
   pending.set({checkoutId:recent.checkoutId,requestId:"",offerRevision:""});
   order.set({...recent,accountId:owner,state:"reconciling",revision:0,coverage:next.coverage,expiresAt:null,serverTime:"",nextCheckAfter:null});
  }
  if(paid()){qr.set("");opened.set(false);deadline=0;tick();}
  if((before&&before!=="permanent"&&next.coverage.state==="permanent")||stage()==="granted")await notify();
 }
 async function run(action:"offer"|"start"|"confirm"|"status"){
  if(!owner||busy()||!foreground)return;
  if(action==="start"&&!(canBuy()||canContinue()))return;
  const ticket=epoch,prior=order(),saved=pending(),since=Date.now();
  const id=prior?.checkoutId||saved?.checkoutId;
  const locator=id?{checkoutId:id}:saved?{requestId:saved.requestId}:undefined;
  busy.set(true);problem.set("");clearTimeout(poll);
  try{
   if(action==="offer"){await readOffer(ticket);return;}
   const start=action==="start";
   if(!start&&!locator)return;
   const input=start?{entitlementKey:"self_hosted_sync",channelId:"vibe_pay",offerRevision:saved?.offerRevision||offer()?.offerRevision,...(saved?.requestId?{requestId:saved.requestId}:{})}:locator;
   const {action:material,...next}=await request<Started>("checkout."+action,input);
   if(ticket!==epoch||!accept(next,since))return;
   if(paid()){pending.set(null);await notify();return;}
   if(stage()==="closed"||stage()==="expired"&&action==="confirm"&&!next.paymentStatus){
    pending.set(null);order.set(null);offer.set(null);await readOffer(ticket);
    if(ticket===epoch&&!order())problem.set("closed");
    return;
   }
   if(!start||!material||stage()!=="pending_action"||!seconds()||!foreground)return;
   if(channel==="qr"&&material.qrPngBase64)qr.set("data:image/png;base64,"+material.qrPngBase64);
   if(channel==="browser"&&material.ticketExpiresAt&&Date.now()-since<Date.parse(material.ticketExpiresAt)-Date.parse(next.serverTime)){
    awaiting=true;
    try{await launch(next.checkoutId);if(ticket===epoch)opened.set(true);}
    catch{if(ticket===epoch){awaiting=false;problem.set("ticket_unavailable");}}
   }
  }catch(error){
   if(ticket!==epoch)return;
   const code=error instanceof Error?error.message:"unknown";
   if(code==="device_revoked"||code==="authentication_required"){reset();problem.set(code);return;}
   problem.set(code);
   if(action==="start"||code==="checkout_not_found"){
    qr.set("");opened.set(false);
    if(!prior&&code!=="membership_permanent")offer.set(null);
    try{await readOffer(ticket);}catch{if(ticket===epoch)offer.set(null);}
    if(ticket===epoch&&code==="membership_permanent"&&paid())problem.set("");
   }
  }finally{
   if(ticket===epoch){
    busy.set(false);
    if(recheck&&foreground){recheck=false;void run("confirm");}else schedule();
   }
  }
 }
 function visibility(show:boolean){
  if(foreground===show)return;
  foreground=show;
  if(!show){stop();return;}
  if(awaiting){
   awaiting=false;
   if(busy())recheck=true;else void run("confirm");
  }else if(!offer())void run("offer");
  else schedule();
 }
 return {offer,order,pending,qr,busy,seconds,opened,problem,coverage,stage,paid,canBuy,canContinue,run,visibility,reset,
  enter(account:string){reset();owner=account;return run("offer");}};
}
