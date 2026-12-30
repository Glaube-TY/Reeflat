import {Image,View,cleanup,effect,lifecycle,untracked} from "nsh";
import {Button} from "./ShellControls";
import {Label,Row,localTime,native,type Page} from "./SettingsControls";
import {checkoutChannel,checkoutSession} from "./checkout";

export function Checkout(p:{scope:Page["scope"];owner?:string;fallback:string;permanent:boolean;call:<T>(op:string,fields?:object)=>Promise<T>;refresh:()=>Promise<void>}){
 const channel=checkoutChannel(p.scope.seed);
 const session=checkoutSession(channel,p.call,checkoutId=>native("account.checkout.open",{checkoutId}),p.refresh);
 const {stage,seconds,canBuy,canContinue,busy,opened,problem,qr,run,paid}=session;
 const say=(zh:string,en:string)=>p.scope.locale()==="zh"?zh:en;
 let visibleOwner:string|undefined;
 effect(()=>{
  const account=p.scope.active()==="sync"?p.owner:undefined;
  if(visibleOwner===account)return;
  visibleOwner=account;
  untracked(()=>{if(account)void session.enter(account);else session.reset();});
 });
 effect(()=>{const active=lifecycle()==="active";untracked(()=>session.visibility(active));});
 cleanup(session.reset);
 const access=()=>{
  const value=session.coverage();
  if(paid())return say("已永久开通自建同步服务","Lifetime access to self-hosted sync");
  if(!value)return p.fallback;
  if(value.state==="term_active"&&value.endsAt)return say("有效至 ","Valid until ")+localTime(value.endsAt,p.scope.locale()).split(" ")[0];
  return value.state==="term_expired"?say("已到期","Expired"):say("未开通","Not active");
 };
 const state=()=>{
  switch(stage()){
   case "granting":return say("已付款，正在确认开通","Payment received. Activating access.");
   case "review":return say("正在核实订单状态，请稍后再试","Checking your order. Try again later.");
   case "expired":return say("付款入口已过期，请核对付款结果","Payment window expired. Check the payment result.");
   case "pending_action":
    if(!seconds())return say("付款入口已过期，请核对付款结果","Payment window expired. Check the payment result.");
    if(qr())return say("请使用支付宝扫码完成付款","Scan with Alipay to pay");
    if(opened())return say("已打开支付宝付款页，完成后返回本页核对","Return here after paying with Alipay.");
    return say("已有待付款订单","Pending order");
   case "granted":return "";
   default:return say("正在核实订单状态","Checking your order");
  }
 };
 const warning=()=>{
  switch(problem()){
   case "":return "";
   case "closed":return say("订单已关闭","Order closed");
   case "offer_changed":return say("商品信息已更新，请重新确认","Offer changed. Check the new terms.");
   case "ticket_unavailable":return say("付款入口不可用，请核对订单","Payment page unavailable. Check your order.");
   case "authentication_required":case "device_revoked":return say("请重新登录后核对","Sign in again to check your order.");
   case "request_conflict":case "checkout_not_found":return say("请重新核对原订单","Check your original order again.");
   default:return say("暂时无法核对订单，请稍后重试","Unable to check orders. Try again later.");
  }
 };
 const expired=()=>stage()==="expired"||stage()==="pending_action"&&!seconds();
 const remaining=()=>Math.floor(seconds()/60)+":"+String(seconds()%60).padStart(2,"0");
 const allowed=()=>!p.permanent&&!paid();
 return <>
  <Row first title={access()}><Button height={44} label={say("刷新状态","Refresh status")} disabled={busy()} press={()=>run("offer")}/></Row>
  <Row stack title={say("Reeflat 自建同步服务 · 一次性买断","Reeflat self-hosted sync · One-time purchase")}
   detail={say("使用自备中枢、对象存储或 WebDAV。不含官方云同步空间。","Use your own hub, object storage or WebDAV. Cloud storage is not included.")}>
   {channel==="restricted"&&<Label text={say("当前为局域网 HTTP 页面，不支持在线支付。请在电脑应用、手机应用或 HTTPS 页面中开通自建同步服务。","Payment is unavailable over HTTP. Use the desktop or mobile app, or an HTTPS page.")}/>}
   {allowed()&&channel!=="restricted"&&session.coverage()?.state==="term_active"&&<Label text={say("已有期限照常计时，不折抵本次买断费用","Your current term continues without a credit toward this purchase.")}/>}
   {allowed()&&canBuy()&&<Button height={44} label={say("使用支付宝开通（¥68.00）","Pay ¥68.00 with Alipay")} disabled={busy()} press={()=>run("start")}/>}
   {!!stage()&&stage()!=="granted"&&<View class="items-center" style={{gap:6}}>
    {!!qr()&&allowed()&&<View style={{backgroundColor:"#ffffff",padding:8,borderRadius:12}}><Image src={qr()} accessibilityLabel={say("支付宝付款码","Alipay payment code")} style={{width:216,height:216}}/></View>}
    {!!qr()&&allowed()&&<Label bold text={say("¥68.00 · 一次性买断","¥68.00 · One-time purchase")}/>}
    <Label medium text={state()}/>
    {seconds()>0&&<Label small numeric text={say("剩余 ","Time left ")+remaining()}/>}
    {allowed()&&canContinue()&&<Button height={44} disabled={busy()} label={channel==="browser"?say("重新打开付款页","Reopen payment page"):say("继续付款（¥68.00）","Continue payment (¥68.00)")} press={()=>run("start")}/>}
    <Button height={44} disabled={busy()} label={expired()?say("核对付款结果","Check payment result"):opened()?say("我已完成付款，立即核对","I’ve paid. Check now"):qr()?say("我已完成付款","I’ve paid"):say("核对订单状态","Check order status")} press={()=>run("confirm")}/>
   </View>}
   {!!warning()&&(problem()!=="unknown"||!!stage())&&<Label small text={warning()}/>}
  </Row>
 </>;
}
