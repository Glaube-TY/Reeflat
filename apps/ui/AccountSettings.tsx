import {Text,View,Scroll,Image,signal,cleanup,effect,type ViewRef} from "nsh";
import {Button,Icon,confirmAction,ring} from "./ShellControls";
import {appearanceTokens as theme} from "./native-appearance";
import {Group,Warning,localTime,Label,Row,copyText,Field,message,native,draft,type Page} from "./SettingsControls";
import {invoke,syncNotice} from "./workbench";
import {eligible,watchSettings,type AccountState} from "./account-state";
import {Synchronization,type Connection,type Hosting} from "./SyncSettings";
import server from "./icons/reeflat-server.svg";
import {Checkout} from "./CheckoutPanel";

type Route="root"|"account-detail"|"sign-in"|"sync-settings"|"sync-service"|"devices"|"device";
type HubSeat={currentHub:boolean;online:boolean};
type Binding={deviceId:string;installationId:string|null;displayName:string;lastActiveAt:string;current:boolean;platform:string};
type Device=HubSeat&Omit<Binding,"deviceId"|"installationId">&{installationId:string;nameRevision:number;nameSource:"auto"|"manual"};
type Devices={seatLimit:number;suggestedName:string;installations:Device[];workspaceDevices:Binding[];truncated:{workspaceDevices:boolean;sessions:boolean}};
type Challenge={limit:number;devices:(HubSeat&{id:string;displayName:string;platform:string;lastSeenAt:string})[];pendingDeviceId?:string};
type History={effectiveAccess:{selfHostedSync:{state:string;endsAt:string|null}};grants:{entitlementKey:string;startsAt:string;endsAt:string|null;status:string;sourceType:string}[];redemptions:{redeemedAt:string;entitlementKey:string}[]};
type Profile={displayName:string;accountNo:string};
export function readableNumber(value:string){
 return /^[1-9][0-9]{9}$/.test(value)?value.slice(0,3)+" "+value.slice(3,6)+" "+value.slice(6):"";
}
export function forDevice(binding:Binding,installationId:string){
 return !!binding.installationId&&binding.installationId===installationId;
}
function Entry(p:{id:string;title:string;subtitle?:string;action?:string;icon:string;first?:boolean;press:(node:ViewRef)=>void}){
 let node:ViewRef;
 return <View ref={item=>node=item} role="button" focusable testID={p.id} accessibilityLabel={[p.title,p.subtitle,p.action].filter(Boolean).join("，")}
  class="flex-row items-center" focusVisibleStyle={ring(-2)} hoverStyle={{backgroundColor:theme()["button-hover-bg"]}} activeStyle={{backgroundColor:theme()["button-active-bg"]}}
  style={{gap:14,minHeight:p.subtitle?68:52,paddingHorizontal:16,paddingVertical:10,borderTopWidth:p.first?0:1,borderColor:theme()["border-soft"]}} onPress={()=>p.press(node)}>
  {p.icon==="server"?<Image src={server} style={{width:22,height:22,tintColor:theme().text}}/>:<Icon name={p.icon} size={22} color={p.icon==="reeflat-account"?theme().accent:theme().text}/>}
  <View style={{flex:1,gap:3}}>
   <Text style={{fontSize:15,fontWeight:500,numberOfLines:1,textOverflow:"ellipsis",color:theme().text}}>{p.title}</Text>
   {!!p.subtitle&&<Label small text={p.subtitle}/>}
  </View>
  {!!p.action&&<Label small text={p.action}/>}
  <Icon name="reeflat-chevron-right" color={theme()["text-muted"]} size={16}/>
 </View>;
}
type Methods={actions:Record<string,boolean>;identities:{identityId:string;provider:string;label:string;canUnbind:boolean}[]};
type Scan={uri:string;code:string;expiresAt:string};
const actions={email:"passwordSignIn","email-login":"emailCodeSignIn",register:"register",recover:"recover",phone:"phoneSignIn",wechat:"wechatSignIn","link-email":"bindEmail","link-phone":"bindPhone","link-wechat":"bindWechat"};
type Mode=keyof typeof actions;
export function displayNameValid(name:string){return [...name].length<=24&&/^[\p{L}\p{N}][\p{L}\p{M}\p{N} _-]*$/u.test(name);}
type HubTargets={generation:string;pending:boolean;offline:boolean;candidates:{id:string;name:string}[]};
function hubSwitch(scope:Page["scope"],operation:()=>()=>boolean,refresh:()=>Promise<void>,perform:(task:()=>Promise<unknown>)=>Promise<void>){
 const zh=()=>scope.locale()==="zh",context=scope.current().context;
 const directory=signal<{devices:Devices|null;targets:HubTargets|null}>({devices:null,targets:null});
 const switching=signal(false),hubs=()=>switching()?{pending:true,candidates:[]}:directory().targets;
 const hubAction=<T,>(action:string,fields:object={})=>invoke<T>("platform.sync.hosting.activate",{context,action,...fields});
 const suggestions=new Set<string>();
 async function list(current:()=>boolean,useHub=true){
  let devices=await invoke<Devices>("platform.account.devices.read",{context});
  if(!current())return;
  const own=devices.installations.find(row=>row.current);
  if(scope.active()==="sync"&&own?.nameSource==="auto"&&devices.suggestedName&&own.displayName!==devices.suggestedName){
   const key=own.installationId+"/"+devices.suggestedName;
   if(!suggestions.has(key)){
    suggestions.add(key);
    await invoke("platform.account.installation.name",{context,mode:"auto"});
    if(!current())return;
    devices=await invoke<Devices>("platform.account.devices.read",{context});
    if(!current())return;
   }
  }
  let targets:HubTargets|null=null;
  if(useHub&&devices.installations.some(item=>item.currentHub)){
   try{targets=await hubAction<HubTargets>("targets");}
   catch(reason){if(current())directory.set({devices,targets:null});throw reason;}
  }
  if(current())directory.set({devices,targets});
 }
 async function switchHub(device:Device){
  const current=operation();
  const target=device.installationId,selection=await hubAction<HubTargets>("targets");
  if(!current())return;
  if(selection.pending||!selection.candidates.some(row=>row.id===target))throw Error("hub_selection_changed");
  const apply=async()=>{
   if(!current())return;
   let failure:unknown;
   switching.set(true);
   try{
    try{await hubAction("switch",{target,generation:selection.generation,offline:selection.offline});}
    catch(reason){failure=reason;}
    for(let attempt=0;current()&&attempt<60;attempt++){
     await new Promise(resolve=>setTimeout(resolve,2000));
     if(!current())return;
     const changed=await hubAction<{pending:boolean;selected:boolean;current:boolean;generation:string}>("targets",{target}).catch(()=>null);
     if(!current())return;
     if(!changed||changed.pending&&changed.selected)continue;
     await refresh();
     if(!current()||!changed.pending&&changed.current&&changed.generation!==selection.generation)return;
     throw failure??Error("hub_selection_changed");
    }
    if(current()){await refresh();throw Error("hub_selection_changed");}
   }finally{switching.set(false);}
  };
  if(selection.offline)confirmAction(scope.locale(),zh()?"旧中枢当前离线，直接切换可能丢失其未同步的修改":"The old hub is offline. Switching now may lose unsynced changes.",zh()?"确认切换":"Switch now",()=>perform(apply));
  else await apply();
 }
 return {hubs,switchHub,list,devices:()=>directory().devices,clear:()=>directory.set({devices:null,targets:null})};
}
function DeviceNotice(p:{scope:Page["scope"];text:string;busy:boolean;refresh:()=>unknown}){
 return <View style={{padding:16,gap:10}}><Warning text={p.text}/><Button height={44} disabled={p.busy} label={p.scope.locale()==="zh"?"刷新设备列表":"Refresh devices"} press={p.refresh}/></View>;
}
export function Account(props:Page){
 const scope=props.scope;
 const t=message(scope),zh=()=>scope.locale()==="zh",context=scope.current().context;
 const account=signal<AccountState|null>(null),methods=signal<Methods|null>(null),history=signal<History|null>(null),limit=signal<Challenge|null>(null);
 const email=signal(""),phone=signal(""),password=signal(""),otp=signal(""),name=signal(""),saved=signal(""),redemption=signal(""),notice=signal("");
 const mode=signal<Mode>("email"),busy=signal(false),error=signal(""),invalid=signal(""),retry=signal(0),redeemWait=signal(0),scan=signal<Scan|null>(null);
 const deviceNotice=signal("");

 const inputs=new Map<string,ViewRef>();
 const editName=signal(false);
 const signed=()=>!!account()?.signedIn;
 const linking=()=>mode().startsWith("link-");
 const mobile=()=>mode()==="phone"||mode()==="link-phone";
 const qr=()=>mode()==="wechat"||mode()==="link-wechat";
 const recipient=()=>mobile()?phone:email;
 const offered=(method:Mode)=>account()?.supported&&(!account()?.portal?method==="email":methods()?.actions[actions[method]]);
 let active=true,polling=false;
 function call<T>(op:string,fields:object={}){return invoke<T>("platform.account."+op,{context,...fields});}
 const owner=()=>account()?.account?.accountId;
 const say=(cn:string,en:string)=>zh()?cn:en;
 const route=signal<Route>("root"),selected=signal(""),accountNo=signal(""),width=signal(320);
 const alias=signal(""),renaming=signal(false),version=signal(0),retryUntil=signal(0),redeemUntil=signal(0);
 let initial:{owner?:string;stamp:ReturnType<typeof syncNotice>;value:Promise<[Connection,Hosting]>}|undefined;
 function consume(owner?:string){
  const captured=initial;
  initial=undefined;
  return captured&&captured.owner===owner&&captured.stamp===syncNotice(context)?captured.value:undefined;
 }
 const summary=signal<{snapshot:Connection;hosting:Hosting}|null>(null);
 const nav=scope.syncNavigation,parents:{page:Route;trigger?:ViewRef}[]=[];
 let syncDirty=()=>false,backButton:ViewRef|undefined;
 const pages=()=>({"root":"","sign-in":say("登录 Reeflat","Sign in to Reeflat"),"sync-settings":say("同步设置","Sync settings"),"account-detail":say("账号详情","Account details"),"sync-service":say("同步服务","Sync service"),devices:say("我的设备","My devices"),device:say("设备详情","Device details")});
 const browser=()=>!!scope.seed.browser;
 const currentSpace=()=>scope.seed.spaceName||scope.seed.spacePath?.split(/[\\/]/).filter(Boolean).pop()||say("当前数据空间","Current space");
 const currentDevice=()=>devices()?.installations.find(item=>item.installationId===selected());
 const dirty=()=>syncDirty()||renaming()||editName()&&name()!==saved()||!!(email()||phone()||otp()||password()||redemption());
 function discard(){
  name.set(saved());editName.set(false);renaming.set(false);alias.set("");email.set("");phone.set("");otp.set("");password.set("");redemption.set("");notice.set("");switchMode("email");
 }
 function openPage(next:Route,trigger?:ViewRef){
  if(scope.writing.size||next===route())return;
  parents.push({page:route(),trigger});route.set(next);error.set("");invalid.set("");
  requestAnimationFrame(()=>backButton?.focus());
 }
 function pop(){
  const parent=parents.pop();
  discard();route.set(parent?.page??"root");
  if(route()==="root")void refresh();
  requestAnimationFrame(()=>parent?.trigger?.focus());
 }
 function back(){
  if(route()==="root")return false;
  if(scope.writing.size)return true;
  if(dirty())confirmAction(scope.locale(),say("放弃尚未保存的修改？","Discard unsaved changes?"),say("放弃修改","Discard"),pop);
  else pop();
  return true;
 }
 if(nav)nav.back=back;
 effect(()=>nav?.title(pages()[route()]));
 cleanup(()=>{if(nav){nav.back=undefined;nav.title("");}});
 draft(scope,"sync",dirty);
 const editing=()=>editName()||dirty();
 const reads=watchSettings(scope,"sync",owner,()=>busy()||editing(),refresh,next=>{
  initial=undefined;
  if(next.blocked||next.revoked){account.set(null);resetIdentity();}
 },true);
 const {hubs,switchHub,list,devices,clear}=hubSwitch(scope,reads.operation,refresh,perform);
 function resetIdentity(){
  initial=undefined;accountNo.set("");summary.set(null);renaming.set(false);alias.set("");selected.set("");clear();history.set(null);methods.set(null);limit.set(null);deviceNotice.set("");notice.set("");
  name.set("");saved.set("");editName.set(false);redemption.set("");email.set("");phone.set("");password.set("");otp.set("");scan.set(null);
 }
 async function refresh(){
  const ticket=reads.begin();
  if(!ticket)return;
  try{
   const current=await call<AccountState>("status");
   if(!ticket.current())return;
   if(account()&&(owner()!==current.account?.accountId||signed()!==current.signedIn))resetIdentity();
   account.set(current);ticket.adopted();
   if(!current.supported)return;
   const readsPending:Promise<void>[]=[];
   if(current.portal)readsPending.push(call<Methods>("methods").then(result=>{if(ticket.current())methods.set(result);}).catch(()=>{if(ticket.current())methods.set(null);}));
   if(!current.signedIn)readsPending.push(call<Challenge|null>("login.limit.status").then(result=>{if(ticket.current())limit.set(result);}));
   else {
    readsPending.push(
     call<Profile>("profile.read").then(profile=>{
      if(!ticket.current())return;
      accountNo.set(profile.accountNo);
      if(!editName()){name.set(profile.displayName);saved.set(profile.displayName);}
     }).catch(()=>{if(ticket.current())accountNo.set("");}),
     list(ticket.current,eligible(current)).then(()=>{if(ticket.current())deviceNotice.set("");},()=>{if(ticket.current())deviceNotice.set(t("account.devicesUnavailable"));}),
     call<History>("grants.read").then(result=>{if(ticket.current())history.set(result);}).catch(()=>{if(ticket.current())history.set(null);})
    );
    if(eligible(current)&&route()!=="sync-settings"){
     const value=Promise.all([invoke<Connection>("platform.sync.bucket.read",{context}),invoke<Hosting>("platform.sync.hosting.read",{context})]);
     initial={owner:owner(),stamp:syncNotice(context),value};
     readsPending.push(value.then(([snapshot,hosting])=>{
     if(ticket.current())summary.set({snapshot,hosting});
    }).catch(()=>{if(ticket.current())summary.set(null);}));
    }else if(!eligible(current)){initial=undefined;summary.set(null);}
   }
   await Promise.all(readsPending);
   if(ticket.current()&&(route()==="sign-in"&&signed()||!signed()&&route()!=="sign-in"&&route()!=="root")){
    parents.length=0;discard();route.set("root");
   }
  }catch{if(ticket.current())error.set(t("account.unknown"));}
  finally{ticket.finish();}
 }
 function switchMode(next:Mode){
  scan.set(null);mode.set(next);otp.set("");password.set("");invalid.set("");error.set("");
 }
 async function complete(){
  password.set("");email.set("");phone.set("");otp.set("");limit.set(null);redemption.set("");switchMode("email");
  await refresh();
 }
 async function perform(task:()=>Promise<unknown>){
  if(busy()||!reads.visible())return;
  const current=reads.operation();
  reads.invalidate(false);scope.writing.add("account");busy.set(true);error.set("");invalid.set("");
  try{await task();}
  catch(reason){
   if(!current())return;
   const code=reason instanceof Error?reason.message:"unknown";
   if(code==="device_limit_reached"&&!signed()){
    const challenge=await call<Challenge|null>("login.limit.status").catch(()=>null);
    if(!current())return;
    limit.set(challenge);
   }
   if(["installation_name_conflict","installation_not_found","current_hub_online","hub_selection_changed","account_profile_conflict"].includes(code)){
    renaming.set(false);alias.set("");editName.set(false);await refresh();
    if(!current())return;
   }
   const messages:Record<string,string>={
    installation_name_conflict:say("设备名已变化，请核对后再改名","Device name changed. Review before renaming."),
    account_profile_conflict:say("昵称已变化，请核对后再编辑","Nickname changed. Review before editing."),
    installation_not_found:say("此设备已移除","Device removed"),
    invalid_argument:say("请输入有效名称，最多 32 个字符","Enter a valid name of up to 32 characters"),
    peer_unreachable:say("两台设备无法互访，请检查局域网连接","The devices cannot reach each other. Check your network."),
    hub_selection_changed:say("中枢正在切换或已变化，请重新核对","Hub changed. Review again."),
    current_hub_online:onlineHub(),offline_hub_confirmation_required:offlineHub(),
    device_limit_reached:say("设备数量已满，请选择要退出的设备","Device limit reached. Choose a device to sign out."),
    entitlement_required:say("请核对自建同步服务状态","Check your sync service"),
    rate_limited:say("操作频繁，请稍后重试","Too many attempts. Please try later."),
    account_busy:say("账号服务繁忙，请稍后重试","Account service busy. Try later."),
    account_service_unavailable:say("账号服务暂时无法连接","Account service unavailable"),
    device_revoked:say("此设备已移除，请重新登录","Device removed. Sign in again."),
    authentication_required:say("登录已失效，请重新登录","Please sign in again")
   };
   error.set(messages[code]??(code.includes("expired")?t("sync.theCodeIsInvalidExpiredOrHasReached"):(code.includes("password")||code==="invalid_credentials")?t("sync.theEmailOrPasswordIsIncorrect"):t("settings.theChangeIsUnconfirmedYourOriginalChoiceIs")));
  }finally{if(!reads.visible())reads.invalidate();busy.set(false);scope.writing.delete("account");}
 }
 const open=()=>native("account.wechat.open",{uri:scan()?.uri});
 async function startScan(){
  const current=reads.operation();
  const ticket=await call<Scan>("wechat.start",{action:signed()?"manage":"signin",language:scope.locale()});
  if(!current())return;
  scan.set(ticket);await open();
 }
 async function poll(){
  const ticket=scan(),current=reads.operation();
  if(!ticket||polling||!active||!current()||busy())return;
  if(Date.now()>=Date.parse(ticket.expiresAt)){scan.set(null);error.set(t("sync.theCodeIsInvalidExpiredOrHasReached"));return;}
  polling=true;
  try{
   const result=await call<{pending?:boolean}>("browser.poll",{code:ticket.code});
   if(current()&&scan()===ticket&&!result.pending)await complete();
  }catch{if(current()&&ticket===scan()){scan.set(null);error.set(t("account.unknown"));}}
  finally{polling=false;}
 }
 effect(()=>{
  if(scope.active()!=="sync")return;
  const auth=route()==="sign-in"||route()==="account-detail";
  if(!auth&&route()!=="sync-service")return;
  const end=auth?retryUntil():redeemUntil(),clock=auth?retry:redeemWait;
  const tick=()=>{clock.set(Math.max(0,Math.ceil((end-Date.now())/1000)));if(auth)void poll();};
  clock.set(Math.max(0,Math.ceil((end-Date.now())/1000)));
  if(!(auth&&scan())&&end<=Date.now())return;
  const timer=setInterval(()=>{tick();if(!scan()&&end<=Date.now())clearInterval(timer);},1000);
  cleanup(()=>clearInterval(timer));
 });
 cleanup(()=>{active=false;scan.set(null);});

 function reject(key:string,text:string){invalid.set(key);error.set(text);inputs.get(key)?.focus();}
 const bind=(key:string)=>(node:ViewRef)=>inputs.set(key,node);
 const problem=(key:string)=>invalid()===key?error():"";
 async function authenticate(send=false){
  const address=recipient()().trim(),action=mode(),current=reads.operation();
  if(mobile()?!/^\+?[0-9]{6,18}$/.test(address):!/^\S+@[^\s@]+\.[^\s@]+$/.test(address))return reject("recipient",t("sync.checkTheEmailPhoneNumberAndPassword"));
  if(send){
   const result=await call<{retryAfter:number}>("code.send",{recipient:address,action});
   if(current()&&mode()===action)retryUntil.set(Date.now()+result.retryAfter*1000);
   return;
  }
  if(action!=="email"&&!/^\d{6}$/.test(otp()))return reject("otp",t("sync.theCodeIsInvalidExpiredOrHasReached"));
  const passwordless=mobile()||action==="email-login";
  if(!passwordless&&(!password()||action!=="email"&&password().length<8))return reject("password",t("sync.checkTheEmailPhoneNumberAndPassword"));
  if(action==="email")await call("login",{email:address,password:password()});
  else await call("code.verify",{action,recipient:address,code:otp(),password:passwordless?"":password()});
  if(current())await complete();
 }
 const saveName=async()=>{
  const requested=name(),displayName=requested.trim().normalize("NFC"),current=reads.operation();
  if(!displayNameValid(displayName))return reject("name",zh()?"请输入 1–24 个字母、数字或汉字，首位不能是符号。":"Use up to 24 letters or numbers.");
  const profile=await call<Profile>("profile.update",{displayName,expectedDisplayName:saved()});
  if(!current())return;
  accountNo.set(profile.accountNo);saved.set(profile.displayName);
  if(name()===requested){name.set(profile.displayName);editName.set(false);}
 };
 const onlineHub=()=>zh()?"该设备是当前数据中枢，请先切换中枢后再移除":"Switch to another hub before removing the current hub.";
 const offlineHub=()=>zh()?"该中枢当前离线，移除后需重新指定新的数据中枢":"This hub is offline. Select another hub after removal.";
 function hubDetail(device:HubSeat){
  if(device.currentHub)return " · "+(device.online?onlineHub():offlineHub());
  return device.online===undefined?"":" · "+(device.online?(zh()?"在线":"Online"):(zh()?"离线":"Offline"));
 }
 function confirm(title:string,target:string,detail:string,operation:string,fields:object={}){
  const current=reads.operation();
  confirmAction(scope.locale(),target+" · "+detail,title,()=>perform(async()=>{
   if(!current())return;
   await call(operation,fields);
   if(current())await complete();
  }));
 }
 async function redeem(){
  const current=reads.operation();
  try{
   const result=await call<{status?:AccountState;redemption:{replayed:boolean};authorizationPending:boolean}>("entitlement.redeem",{accountId:account()?.account?.accountId,code:redemption().trim()});
   if(!current())return;
   notice.set(t(!result.status?"sync.redemptionRefreshPending":result.authorizationPending?"sync.redemptionAuthorizationPending":result.redemption.replayed?"sync.redemptionReplayed":"sync.redemptionConfirmed"));
   redemption.set("");await refresh();
  }catch(reason){
   if(!current())return;
   const code=reason instanceof Error?reason.message:String(reason);
   if(code==="membership_permanent"){notice.set(t("sync.membershipPermanentNoCode"));return;}
   if(code==="membership_expiry_out_of_range"){notice.set(t("sync.membershipExpiryOutOfRange"));return;}
   if(code.includes("rate"))redeemUntil.set(Date.now()+1000*(Number((reason as {result?:{retryAfter?:number}}).result?.retryAfter)||60));
   notice.set(t(code.includes("rate")?"sync.redemptionRateLimited":"sync.redemptionRetrySameCode"));
  }
 }
 const alternative=(key:Mode,label:string)=><>{offered(key)&&<Button variant="text" disabled={busy()} label={label} press={()=>switchMode(key)}/>}</>;
 const channels=()=>["email","phone","wechat"].filter(key=>key==="email"||offered(key as Mode));
 const tabMode=(channel:string):Mode=>channel==="email"&&!offered("email")?"email-login":channel as Mode;
 const signIn=()=> <View style={{maxWidth:336,width:"100%",alignSelf:"center",paddingHorizontal:20,paddingVertical:24,gap:12}}>
  {!linking()&&<>
   <View class="items-center justify-center" style={{gap:8,height:102}}><Icon name="reeflat-logo" size={40} color={theme().accent}/>
    <Text style={{fontSize:18,fontWeight:600,color:theme().text}}>{t("sync.signInToReeflat")}</Text><Label small text={t("sync.signInToUseSync")}/>
   </View>
   <View class="flex-row" role="tablist">
    {channels().map(key=>{
     const active=()=>(qr()?"wechat":mobile()?"phone":"email")===key;
     const color=()=>active()?theme().accent:theme()["tab-text"];
     return <View role="tab" focusable class="flex-row items-center justify-center flex-1" style={{height:44,gap:6,borderBottomWidth:2,borderColor:active()?theme().accent:theme()["border-soft"]}} onPress={()=>switchMode(tabMode(key))}>
     <Icon color={color()} name={key==="email"?"reeflat-mail":key==="phone"?"reeflat-phone":"reeflat-messages"} size={15}/><Label color={color()} text={t("sync."+(key==="phone"?"mobileNumber":key))}/>
    </View>;})}
   </View>
  </>}
  {qr()?<Button label={scan()?(zh()?"重新打开授权页":"Reopen browser"):t("sync.wechat")} disabled={busy()} press={()=>perform(scan()?open:startScan)}/>:<>
   <View style={{gap:8}}><Label text={t(mobile()?"sync.mobileNumber":"sync.email")}/>
    <Field autoCorrect={false} placeholder="" label={t(mobile()?"sync.mobileNumber":"sync.email")} limit={254} value={recipient()()} set={value=>recipient().set(value)} submit={()=>inputs.get(mode()==="email"?"password":"otp")?.focus()} bind={bind("recipient")} error={problem("recipient")}/>
   </View>
   {mode()!=="email"&&<View class="flex-row items-center" style={{gap:8}}>
    <Field autoCorrect={false} label={t("sync.verificationCode")} limit={6} value={otp()} set={otp.set} bind={bind("otp")} error={problem("otp")}/>
    <Button label={retry()?retry()+" s":t("sync.sendCode")} disabled={!!retry()||busy()} press={()=>perform(()=>authenticate(true))}/>
   </View>}
   {!mobile()&&mode()!=="email-login"&&<View style={{gap:6}}>
    <View class="flex-row items-center justify-between"><Label text={t("sync.password")}/>{mode()==="email"&&alternative("recover",t("sync.forgotPassword"))}</View>
    <Field autoCorrect={false} placeholder="" label={t("sync.password")} secret limit={512} value={password()} set={password.set} bind={bind("password")} error={problem("password")} submit={()=>perform(authenticate)}/>
   </View>}
   <Button variant="primary" height={44} disabled={busy()||!offered(mode())||!recipient()().trim()||mode()==="email"&&!password()} label={mode()==="register"?t("sync.createAnAccount"):linking()?(zh()?"绑定":"Link"):mode()==="recover"?t("sync.forgotPassword"):t("sync.signIn")} press={()=>perform(authenticate)}/>
  </>}
  <View class="flex-row justify-between">
   {mode()==="email"?<>{alternative("email-login",t("sync.useAVerificationCode"))}{alternative("register",t("sync.createAnAccount"))}</>:<Button variant="text" label={t("account.cancelAction")} press={()=>switchMode("email")}/>}
  </View>
 </View>;
 const basics=()=> <Group title={t("account.basics")}>
   <Row first stack={editName()} avatar={!editName()} bold title={editName()?t("workbench.displayName"):accountLabel()}>
    {editName()?<><Field label={t("workbench.displayName")} value={name()} set={name.set} bind={bind("name")} error={problem("name")}/><Button height={44} label={zh()?"保存":"Save"} disabled={busy()||name()===saved()} press={()=>perform(saveName)}/><Button height={44} label={t("workbench.cancel")} press={()=>{name.set(saved());editName.set(false);}}/></>:<Button icon="reeflat-rename" label={t("workbench.editDisplayName")} press={()=>editName.set(true)}/>}
   </Row>
   <Row>
    <View class="flex-row items-center" style={{flex:1,gap:8,justifyContent:"space-between"}}>
    <Label medium text={say("账号编号","Account number")}/>
    <View class="flex-row items-center" style={{gap:6}}>
    <Label numeric text={readableNumber(accountNo())||unavailable()}/>
    {!!readableNumber(accountNo())&&<Button height={44} variant="text" label={say("复制","Copy")} press={()=>copyText(scope.locale(),accountNo())}/>}
    </View></View>
   </Row>
  </Group>;
 const security=()=> <Group title={t("account.security")}>
   {!!account()&&!signed()&&!limit()&&signIn()}
   {!!limit()&&<>
    <Row first title={t("sync.chooseDeviceToSignOut")} detail={say("设备上限 ","Device limit ")+limit()!.limit}/>
    {limit()!.devices.map(device=>{
     const detail=recent(device.lastSeenAt);
     return <Row title={device.displayName} detail={detail+hubDetail(device)}><Button disabled={!!device.currentHub&&!!device.online||busy()||!!limit()?.pendingDeviceId&&limit()?.pendingDeviceId!==device.id} label={t("account.replaceSeat")} press={()=>confirm(t("account.replaceSeat"),device.displayName+" · "+detail,device.currentHub?offlineHub():t("account.replaceSeatConfirm"),"login.replace",{deviceId:device.id})}/></Row>;
    })}
    <Button label={t("account.cancelAction")} press={()=>perform(async()=>{await call("login.cancel");await complete();})}/>
   </>}
   {signed()&&<>
    <Row first title={t("sync.signInMethods")} detail={!methods()?unavailable():undefined}/>
    {methods()?.identities.map(identity=><Row title={identity.label||({email:say("邮箱","Email"),phone:say("手机","Phone"),wechat:say("微信","WeChat")}[identity.provider]??t("sync.signInMethods"))}>{!browser()&&<Button disabled={!identity.canUnbind||busy()} label={t("account.unlink")} press={()=>confirm(t("account.unlink"),identity.label||identity.provider,t("account.unlinkConfirm"),"identity.unlink",{identityId:identity.identityId})}/>}</Row>)}
    <View class="flex-row flex-wrap">{alternative("link-email",t("sync.linkEmail"))}{alternative("link-phone",t("sync.linkPhone"))}{alternative("link-wechat",t("sync.linkWechat"))}</View>
    {linking()&&signIn()}

   </>}
   {signed()&&browser()&&<Row title={guidance()}/>}
  </Group>;
 const accountLabel=()=>saved()||account()?.account?.emailLabel||say("我的账号","My account");
 const serviceName=()=>say("自建同步服务","Self-hosted sync");
 const unavailable=()=>say("暂无法核实","Could not verify");
 const coverage=()=>{
  const access=history()?.effectiveAccess.selfHostedSync;
  if(!access)return unavailable();
  if(access.state==="permanent")return say("已永久开通","Lifetime access");
  if(access.state==="term_expired"||access.endsAt&&Date.parse(access.endsAt)<=Date.now())return say("已到期","Expired");
  if(access.state==="term_active"&&access.endsAt)return say("有效至 ","Valid until ")+localTime(access.endsAt,scope.locale()).split(" ")[0];
  return say("未开通","Not active");
 };
 const spaceStatus=()=>{
  const info=summary(),local=browser()?say("保存在此服务器","Stored on this server"):say("仅保存在此设备","Only on this device");
  if(!account())return t("sync.loading");
  if(!signed())return local;
  if(!eligible(account()))return account()?.account?.membershipState==="term_expired"?say("同步服务已到期","Sync access expired"):say("尚未开启同步","Sync is not enabled");
  if(!info)return unavailable();
  const {snapshot,hosting}=info,progress=hosting.progress;
  if(snapshot.revoked||hosting.revoked)return say("同步已撤销","Access revoked");
  if(snapshot.pending||snapshot.unconfirmed)return say("正在核对同步方式","Checking sync method");
  if(snapshot.moved||hosting.changed)return say("同步目标有变化","Sync destination changed");
  if(snapshot.unlock)return say("需要输入同步密码","Sync password required");
  const count=Math.max(snapshot.conflicts,progress?.conflicts??0);
  if(count)return say("有 "+count+" 项内容需要选择",count+" conflicts to review");
  if(progress?.validationFailed)return say("有内容未通过校验","Verification failed");
  if(snapshot.offline)return snapshot.local==="bucket"?say("存储暂时离线","Storage offline"):say("中枢暂时离线","Hub offline");
  if(snapshot.paused)return say("已暂停","Paused");
  if(snapshot.weak)return say("存储仅支持有限同步","Limited storage support");
  if(snapshot.local==="none")return local;
  if(snapshot.dirty||progress?.pendingSend||progress?.pendingReceive||progress?.pendingMaterialization)return say("有内容等待同步","Changes pending");
  if(!snapshot.active)return unavailable();
  return snapshot.local==="bucket"?(snapshot.kind==="s3"?"S3":"WebDAV")+say(" · 同步已开启"," · Sync enabled"):say("数据中枢 · 同步已开启","Hub · Sync enabled");
 };
 const spaceAction=()=>!signed()?say("登录","Sign in"):!eligible(account())?pages()["sync-service"]:summary()?.snapshot.revoked?say("重新授权","Authorize"):summary()?.snapshot.conflicts?say("处理冲突","Review"):pages()["sync-settings"];
 const devicesTitle=()=>say("我的设备","My devices");
 const platformIcon=(platform:string)=>platform==="docker"?"server":["android","ios"].includes(platform)?"reeflat-phone":"reeflat-device";
 const recent=(stamp:string)=>say("最近连接 ","Last connected ")+localTime(stamp,scope.locale());
 const deviceInfo=(item:Device)=>[item.current?(browser()?say("此服务器","This server"):say("本机","This device")):"",item.currentHub?say("当前中枢","Current hub"):"",item.online?say("在线","Online"):say("离线","Offline")].filter(Boolean).join(" · ");
 const deviceCount=()=>devices()?say("已登录 ","Signed in on ")+devices()!.installations.length+" / "+devices()!.seatLimit+say(" 台设备"," devices"):unavailable();
 const guidance=()=>say("请在电脑或手机应用中管理","Manage in the desktop or mobile app");
 const root=()=> <>
  <View style={{borderRadius:parseFloat(theme()["card-radius"]),backgroundColor:theme()["card-bg"],overflow:"hidden"}}>
   <Entry id="sync-account" first icon="reeflat-account" title={signed()?accountLabel():pages()["sign-in"]} subtitle={signed()?say("已登录 · 账号详情","Signed in · Account details"):say("登录后可开通自建同步服务与管理设备","Sign in to manage sync and devices")} press={node=>openPage(signed()?"account-detail":"sign-in",node)}/>
  </View>
  <Group title={say("当前空间","Current space")}>
   <Entry id="sync-space" first icon="reeflat-sync" title={currentSpace()} subtitle={spaceStatus()} action={spaceAction()} press={node=>openPage(!signed()?"sign-in":eligible(account())?"sync-settings":"sync-service",node)}/>
  </Group>
  {signed()&&<>
   <Group title={pages()["sync-service"]}>
    <Entry id="sync-service" first icon="reeflat-database" title={serviceName()} subtitle={coverage()} press={node=>openPage("sync-service",node)}/>
   </Group>
   <Group title={devicesTitle()}>
    <Entry id="sync-devices" first icon={browser()?"server":scope.seed.mobile?"reeflat-phone":"reeflat-device"} title={devices()?deviceCount():account()?.suggestedName||devicesTitle()} subtitle={devices()?undefined:localDevice()} press={node=>openPage("devices",node)}/>
    {devices()?.installations.map((item,index)=><Entry id={"sync-device-"+index} title={item.displayName} icon={platformIcon(item.platform)} subtitle={deviceInfo(item)} press={node=>showDevice(item,node)}/>)}
   </Group>
  </>}
 </>;
 const localDevice=()=>[browser()?say("此服务器","This server"):say("本机","This device"),unavailable()].join(" · ");
 function showDevice(item:Device,node:ViewRef){
  selected.set(item.installationId);openPage("device",node);
 }
 const waiting=()=>busy()||!!hubs()?.pending;
 const orphaned=()=>devices()?.workspaceDevices.filter(binding=>!devices()?.installations.some(device=>forDevice(binding,device.installationId)))??[];
 function revoke(binding:Binding){
  confirm(say("撤销对此空间的访问","Revoke space access"),binding.displayName+" · "+currentSpace(),say("只停止同步此空间。该设备仍保持登录，不释放名额。本地文件保留。","Stop syncing this space only. The device stays signed in and keeps its slot and local files."),"workspace-device.revoke",{deviceId:binding.deviceId});
 }
 const bindingRow=(binding:Binding,hub=false)=><Row first title={binding.displayName} detail={recent(binding.lastActiveAt)} stack>
  {!browser()&&!binding.current&&<Button height={44} disabled={waiting()||hub} variant="text" color={theme().danger} label={say("撤销对此空间的访问","Revoke space access")} press={()=>revoke(binding)}/>}
 </Row>;
 const deviceList=()=> <>
  <Group title={deviceCount()}>
   {devices()?.installations.map((item,index)=><Entry first={index===0} id={"device-row-"+index} title={item.displayName} icon={platformIcon(item.platform)} subtitle={deviceInfo(item)+" · "+recent(item.lastActiveAt)} press={node=>showDevice(item,node)}/>)}
   {!devices()&&<Row first>
    {browser()?<Image src={server} style={{width:22,height:22,tintColor:theme().text}}/>:<Icon name={scope.seed.mobile?"reeflat-phone":"reeflat-device"} size={22} color={theme().text}/>}
    <View style={{flex:1,gap:2}}><Label medium text={account()?.suggestedName||devicesTitle()}/><Label small text={localDevice()}/></View>
   </Row>}
  </Group>
  {!!orphaned().length&&<Group title={say("此空间的其他访问权限","Other access to this space")}>{orphaned().map(item=>bindingRow(item))}</Group>}
  {browser()&&<Label small text={guidance()}/>}
 </>;
 async function changeAlias(item:Device,reset:boolean){
  const current=reads.operation();
  const reply=await call<{displayName:string}>("installation.name",{installationId:item.installationId,expectedRevision:reset?item.nameRevision:version(),mode:reset?"reset":"manual",...(!reset?{displayName:alias().trim()}:{})});
  if(!current())return;
  renaming.set(false);alias.set("");await refresh();
  if(current())notice.set(reply.displayName);
 }
 function devicePage(item:Device){
  const linked=()=>devices()?.workspaceDevices.filter(binding=>forDevice(binding,item.installationId))??[];
  const protectedHub=()=>item.currentHub&&item.online;
  const removeTitle=()=>say("从账号移除此设备","Remove from account");
  const remove=()=>{
   const apply=()=>confirm(removeTitle(),item.displayName,say("将退出此设备并释放名额，同时撤销所有空间的访问。本地文件保留。","Sign out, free the slot and revoke all space access. Local files stay."),"installation.release",{installationId:item.installationId,...(item.currentHub?{confirmHub:"offline"}:{})});
   if(item.currentHub)confirmAction(scope.locale(),offlineHub(),say("继续移除","Continue"),apply);
   else apply();
  };
  return <>
   <Group title={deviceInfo(item)}>
    <Row first stack title={item.displayName} detail={(item.nameSource==="manual"?say("自定义名称","Custom name"):say("系统名称","System name"))+" · "+recent(item.lastActiveAt)}>
     {renaming()?<>
      <Field height={44} label={say("设备名称","Device name")} value={alias()} set={alias.set} autoCorrect={false}/>
      <View class="flex-row" style={{gap:10}}>
       <Button height={44} label={say("保存","Save")} disabled={busy()||!alias().trim()||alias().trim()===item.displayName} press={()=>perform(()=>changeAlias(item,false))}/>
       <Button height={44} label={t("workbench.cancel")} press={()=>{renaming.set(false);alias.set("");}}/>
      </View>
     </>:<>
      <Button height={44} label={say("重命名设备","Rename device")} disabled={busy()} press={()=>{version.set(item.nameRevision);alias.set(item.displayName);renaming.set(true);}}/>
      {item.nameSource==="manual"&&<Button height={44} variant="text" label={say("恢复系统默认名称","Restore system name")} disabled={busy()} press={()=>perform(()=>changeAlias(item,true))}/>}
     </>}
    </Row>
    {!item.currentHub&&hubs()?.candidates.some(row=>row.id===item.installationId)&&<Row><Button height={44} disabled={waiting()} label={say("设为数据中枢","Set as data hub")} press={()=>perform(()=>switchHub(item))}/></Row>}
   </Group>
   {!!linked().length&&<Group title={currentSpace()}>{linked().map(binding=>bindingRow(binding,protectedHub()))}</Group>}
   {hubs()?.pending&&<Label text={say("正在核对数据并切换中枢…","Checking the hub switch…")}/>}
   {browser()?<Label small text={guidance()}/>:!item.current&&<>
    {protectedHub()&&<Warning text={onlineHub()}/>}
    <Button height={44} variant="text" color={theme().danger} disabled={waiting()||protectedHub()} label={removeTitle()} press={remove}/>
   </>}
  </>;
 }
 const deviceAlerts=()=> <>
  {devices()?.truncated.workspaceDevices&&<Warning text={say("仅显示最近的空间访问记录","Only recent space access is shown")}/>}
  {!!deviceNotice()&&<DeviceNotice scope={scope} text={deviceNotice()} busy={busy()} refresh={()=>perform(refresh)}/>}
 </>;
 const service=()=> <>
  <Group title={serviceName()}>
   <Checkout scope={scope} owner={owner()} fallback={coverage()} permanent={history()?.effectiveAccess.selfHostedSync.state==="permanent"||account()?.account?.membershipState==="permanent"} call={call} refresh={async()=>{await call("refresh");await refresh();}}/>
  </Group>
  {account()?.redemptionAvailable&&<Group title={say("兑换码","Redemption code")}>
   <Row first stack><Field height={44} autoCorrect={false} secret limit={64} label={t("sync.redemptionCode")} value={redemption()} set={redemption.set}/><Button height={44} label={redeemWait()?redeemWait()+" s":t("sync.redeemCode")} disabled={busy()||!redemption().trim()||!!redeemWait()} press={()=>perform(redeem)}/></Row>
  </Group>}
  {history()&&!!(history()!.grants.length||history()!.redemptions.length)&&<Group title={say("近期记录","Recent activity")}>
   {history()!.grants.slice(0,30).map((grant,index)=><Row first={index===0} title={benefit(grant.entitlementKey)} detail={[source(grant.sourceType),localTime(grant.startsAt,scope.locale())].join(" · ")}><Label text={grant.status==="active"?say("生效中","Active"):grant.status==="expired"?say("已到期","Expired"):say("已撤销","Revoked")}/></Row>)}
   {history()!.redemptions.map(item=><Row title={benefit(item.entitlementKey)} detail={localTime(item.redeemedAt,scope.locale())}><Label text={say("已兑换","Redeemed")}/></Row>)}
  </Group>}
 </>;
 const benefit=(key:string)=>key==="official_cloud_hub"?say("官方云同步会员","Cloud sync membership"):serviceName();
 const source=(key:string)=>({payment:say("在线购买","Purchase"),redemption:say("兑换码","Code"),admin_grant:say("管理员赠予","Admin grant"),migration_backfill:say("历史权益","Previous access")}[key]??say("服务记录","Service record"));
 const page=()=>{
  switch(route()){
   case "sync-service":return service();
   case "sign-in":return security();
   case "account-detail":return <>
    {basics()}{security()}
    <Button height={44} variant="text" color={theme().danger} disabled={busy()} label={say("退出此设备","Sign out of this device")} press={()=>confirm(say("退出此设备","Sign out"),accountLabel(),browser()?say("将退出此服务器的账号登录，保留本地数据。","Sign out on this server and keep local files."):say("将退出此设备的账号登录，保留本地数据。","Sign out on this device and keep local files."),"logout")}/>
   </>;
   case "devices":return <>{deviceList()}{deviceAlerts()}</>;
   case "device":return <>{currentDevice()?devicePage(currentDevice()!):<Label text={say("设备列表已变化，请返回核对","Device list changed. Go back to review.")}/>}{deviceAlerts()}</>;
   case "sync-settings":return <Synchronization initial={consume} scope={scope} collect={check=>syncDirty=check} service={()=>openPage(signed()?"sync-service":"sign-in")}/>;
  }
 };
 const padding=()=>width()>560?26:16;
 return <View style={{flex:1,minHeight:0}} onLayout={event=>width.set(Math.max(1,event.bounds.size.width))}>
  <View style={{flex:1,display:route()==="root"?"flex":"none",pointerEvents:route()==="root"?"auto":"none"}} accessibilityElementsHidden={route()!=="root"}>
   <Scroll smoothWheel class="flex-1" testID="settings-content-sync">
    <View style={{width:width(),paddingHorizontal:padding(),paddingVertical:16,gap:18}}>
     {root()}
     {!!error()&&<Warning text={error()}/>}
    </View>
   </Scroll>
  </View>
  {route()!=="root"&&<>
   {nav?.wide()&&<View class="flex-row items-center" style={{height:56,gap:12,paddingHorizontal:12}}>
    <Button height={44} width={44} variant="icon" icon="reeflat-chevron-left" label={t("workbench.mobileBack")} testID="sync-back" bind={node=>backButton=node} press={back}/>
    <Text role="header" style={{fontSize:16,fontWeight:600,color:theme().text}}>{pages()[route()]}</Text>
   </View>}
   <Scroll smoothWheel class="flex-1" testID="sync-detail">
    <View style={{width:width(),paddingHorizontal:padding(),paddingVertical:14,gap:16}}>
     {page()}
     {!!notice()&&<Label text={notice()}/>}
     {!!error()&&!invalid()&&<Warning text={error()}/>}
    </View>
   </Scroll>
  </>}
 </View>;
}
