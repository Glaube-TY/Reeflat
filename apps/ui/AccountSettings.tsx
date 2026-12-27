import {Text,View,signal,cleanup,effect,untracked,type ViewRef} from "nsh";
import {Button,Icon,confirmAction} from "./ShellControls";
import {appearanceTokens as theme} from "./native-appearance";
import {Group,Warning,localTime,Label,Row,copyText,Field,message,native,closeDialog,draft,type Page} from "./SettingsControls";
import {invoke,syncNotice,type SyncNotice,type Locale} from "./workbench";

export interface AccountState {signedIn:boolean;supported:boolean;portal?:string;redemptionAvailable?:boolean;entitlements:string[];account?:{accountId:string;emailLabel:string;membershipState?:string;expiresAt?:string}}
type HubSeat={currentHub?:boolean;online?:boolean};
type Device=HubSeat&{installationId:string;deviceId:string;label:string;platform:string;current:boolean;lastActiveAt:string};
type AccountSession={installationId:string|null;current:boolean;lastActiveAt:string};
type Devices={installations:Device[];workspaceDevices:Device[];sessions:AccountSession[]};
type Challenge={devices:(HubSeat&{id:string;displayName:string;platform:string;lastSeenAt:string})[];pendingDeviceId?:string};
type History={grants:{entitlementKey:string;endsAt:string;status:string}[];redemptions:{redeemedAt:string;entitlementKey:string}[]};
type Methods={actions:Record<string,boolean>;identities:{identityId:string;provider:string;label:string;canUnbind:boolean}[]};
type Scan={uri:string;code:string;expiresAt:string};
const actions={email:"passwordSignIn","email-login":"emailCodeSignIn",register:"register",recover:"recover",phone:"phoneSignIn",wechat:"wechatSignIn","link-email":"bindEmail","link-phone":"bindPhone","link-wechat":"bindWechat"};
type Mode=keyof typeof actions;
export function displayNameValid(name:string){return [...name].length<=24&&/^[\p{L}\p{N}][\p{L}\p{M}\p{N} _-]*$/u.test(name);}
export function installationCode(installationId:string,peers:string[]){
 let length=8;
 while(length<installationId.length&&peers.some(peer=>peer!==installationId&&peer.endsWith(installationId.slice(-length))))length+=4;
 return installationId.slice(-length);
}
export function currentSessionDetail(sessions:AccountSession[],installations:Pick<Device,"installationId"|"label"|"platform">[],locale:Locale,signedIn:string){
 const current=sessions.find(session=>session.current);
 if(!current)return undefined;
 const installation=installations.find(device=>device.installationId===current.installationId);
 return [installation?.label||installation?.platform||signedIn,localTime(current.lastActiveAt,locale)].join(" · ");
}
type HubTargets={generation:string;pending:boolean;offline:boolean;candidates:{id:string;name:string}[]};
export function settingsReads(visible:()=>boolean,owner:()=>string|undefined,revision:()=>SyncNotice|undefined){
 let sequence=0,dirty=true,pending=false;
 function invalidate(force=true){sequence++;dirty=force||dirty||pending;pending=false;}
 function begin(){
  if(!visible()){invalidate();return;}
  const ticket=++sequence,stamp=revision();
  let account=owner();
  dirty=false;pending=true;
  return {
   current:()=>ticket===sequence&&visible()&&revision()===stamp&&owner()===account,
   adopted:()=>{account=owner();},
   finish:()=>{if(ticket===sequence)pending=false;}
  };
 }
 return {begin,invalidate,ready:()=>visible()&&dirty};
}
export function watchSettings(scope:Page["scope"],tab:string,owner:()=>string|undefined,blocked:()=>boolean,read:()=>Promise<void>,changed?:(next:SyncNotice)=>void,identity?:()=>string){
 const context=scope.current().context,revision=()=>syncNotice(context);
 let alive=true,access=0,previous=untracked(revision),key=untracked(()=>identity?.());
 const visible=()=>alive&&scope.current().context===context&&scope.active()===tab;
 const reads=settingsReads(visible,owner,revision);
 effect(()=>{
  const stamp=revision(),next=identity?.(),show=visible(),hold=blocked();
  if(stamp!==previous||key!==next){
   previous=stamp;key=next;reads.invalidate();
   if(stamp?.blocked||stamp?.revoked)access++;
   if(stamp)untracked(()=>changed?.(stamp));
  }
  if(!show||hold)reads.invalidate(false);
  else if(reads.ready())void Promise.resolve().then(()=>{if(reads.ready()&&!blocked())return read();});
 });
 cleanup(()=>{alive=false;reads.invalidate();});
 function operation(){
  const token=access,account=owner();
  return ()=>visible()&&access===token&&owner()===account;
 }
 return {...reads,visible,operation};
}
function hubSwitch(scope:Page["scope"],operation:()=>()=>boolean,refresh:()=>Promise<void>,perform:(task:()=>Promise<unknown>)=>Promise<void>){
 const zh=()=>scope.locale()==="zh",context=scope.current().context;
 const directory=signal<{devices:Devices|null;targets:HubTargets|null}>({devices:null,targets:null});
 const switching=signal(false),hubs=()=>switching()?{pending:true,candidates:[]}:directory().targets;
 const hubAction=<T,>(action:string,fields:object={})=>invoke<T>("platform.sync.hosting.activate",{context,action,...fields});
 async function list(current:()=>boolean,useHub=true){
  const devices=await invoke<Devices>("platform.account.devices.read",{context});
  if(!current())return;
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
export function SyncDevices(props:Page&{useHub:boolean;accountId?:string;hold:boolean;refreshStatus:()=>Promise<void>}){
 const scope=props.scope,zh=()=>scope.locale()==="zh",t=message(scope);
 const busy=signal(false),notice=signal(""),readFailed=signal(false),owner=()=>props.accountId;
 const reads=watchSettings(scope,"sync",owner,()=>busy()||props.hold,read,
  next=>{if(next.revoked||next.blocked)clear();},()=>String(owner())+"/"+props.useHub);
 const {hubs,list,devices,clear,switchHub}=hubSwitch(scope,reads.operation,refresh,perform);
 const installations=()=>devices()?.installations??[];
 async function read(){
  const ticket=reads.begin();
  if(!ticket)return;
  try{
   await list(ticket.current,props.useHub);
   if(ticket.current())readFailed.set(false);
  }catch{if(ticket.current())readFailed.set(true);}
  finally{ticket.finish();}
 }
 async function refresh(){await Promise.all([read(),props.refreshStatus()]);}
 async function perform(task:()=>Promise<unknown>){
  if(busy()||!reads.visible()||props.hold)return;
  const current=reads.operation();
  reads.invalidate(false);busy.set(true);notice.set("");scope.writing.add("sync-devices");
  try{await task();}
  catch(reason){
   if(!current())return;
   const code=String(reason);
   notice.set(code.includes("peer_unreachable")?(zh()?"两台设备无法互访，请检查局域网连接":"Check the local network between the devices."):code.includes("current_hub_online")?(zh()?"请先切换中枢后再移除":"Switch hubs before removing this device."):t("account.historyUnavailable"));
  }finally{if(!current())reads.invalidate();busy.set(false);scope.writing.delete("sync-devices");}
 }
 function remove(device:Device){
  const warning=device.currentHub?(zh()?"此中枢已离线，移除后需要重新选择中枢。":"This hub is offline. Select a new hub after removal."):t("account.releaseSeatConfirm");
  const current=reads.operation();
  confirmAction(scope.locale(),(device.label||device.platform)+" · "+warning,zh()?"移除":"Remove",()=>perform(async()=>{
   if(!current())return;
   await invoke("platform.account.installation.release",{context:scope.current().context,installationId:device.installationId,...(device.currentHub?{confirmHub:"offline"}:{})});
   if(current())await refresh();
  }));
 }

 return <Group title={zh()?"我的同步设备":"My sync devices"}>
  {(!!notice()||readFailed())&&<DeviceNotice scope={scope} text={notice()||t("account.historyUnavailable")} busy={busy()} refresh={()=>perform(refresh)}/>}
  {hubs()?.pending&&<Row first title={zh()?"正在核对数据并切换中枢…":"Verifying the new hub…"}/>}
  {installations().map((device,index)=><Row first={!index} title={device.label||device.platform} badge={device.currentHub?(zh()?"当前中枢":"Current hub"):undefined} detail={[device.platform,device.online===undefined?"":device.online?(zh()?"在线":"Online"):(zh()?"离线":"Offline"),device.current?(zh()?"本机":"This device"):""].filter(Boolean).join(" · ")}>
   <View class="flex-row items-center flex-wrap" style={{gap:6}}>
    {props.useHub&&hubs()?.candidates.some(row=>row.id===device.installationId)&&<Button height={44} disabled={busy()||!!hubs()?.pending} label={zh()?"切为中枢":"Use as hub"} press={()=>perform(()=>switchHub(device))}/>}
    {!device.current&&<Button height={44} variant="text" disabled={busy()||!!hubs()?.pending||!!device.currentHub&&!!device.online} label={zh()?"移除":"Remove"} press={()=>remove(device)}/>}
   </View>
  </Row>)}
  <Row first={!installations().length}><Button height={44} variant="text" label={zh()?"前往个人账号":"Personal account"} press={()=>scope.select("account")}/></Row>
 </Group>;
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
 const editing=()=>editName()||!!(email()||phone()||otp()||password()||redemption());
 const reads=watchSettings(scope,"account",owner,()=>busy()||editing(),refresh,next=>{
  if(next.blocked||next.revoked){account.set(null);resetIdentity();}
 });
 const {hubs,switchHub,list,devices,clear}=hubSwitch(scope,reads.operation,refresh,perform);
 function resetIdentity(){
  clear();history.set(null);methods.set(null);limit.set(null);deviceNotice.set("");notice.set("");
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
   if(current.portal)readsPending.push(call<Methods>("methods").then(result=>{if(ticket.current())methods.set(result);}));
   if(!current.signedIn)readsPending.push(call<Challenge|null>("login.limit.status").then(result=>{if(ticket.current())limit.set(result);}));
   else readsPending.push(
    call<{displayName:string}>("profile.read").then(profile=>{
     if(!ticket.current())return;
     if(name()===saved()&&!editName())name.set(profile.displayName);
     saved.set(profile.displayName);
    }),
    list(ticket.current).then(()=>{if(ticket.current())deviceNotice.set("");},()=>{if(ticket.current())deviceNotice.set(t("account.historyUnavailable"));}),
    call<History>("grants.read").then(result=>{if(ticket.current())history.set(result);})
   );
   await Promise.all(readsPending.map(result=>result.catch(()=>{if(ticket.current())error.set(t("account.historyUnavailable"));})));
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
   if(code.includes("hub_selection_changed")){deviceNotice.set(zh()?"中枢状态已变化，请刷新设备列表":"Hub changed. Refresh the device list.");return;}
   if(code.includes("limit")&&!signed()){
    const challenge=await call<Challenge|null>("login.limit.status").catch(()=>null);
    if(!current())return;
    limit.set(challenge);
   }
   error.set(code.includes("peer_unreachable")?(zh()?"两台设备无法互访，请检查局域网连接":"The two devices cannot reach each other. Check your local network."):code.includes("hub_selection_changed")?(zh()?"中枢状态已变化，请刷新设备列表":"Hub changed. Refresh the device list."):code.includes("current_hub_online")?onlineHub():code.includes("offline_hub_confirmation_required")?offlineHub():code.includes("limit")?(zh()?"设备席位已满，请先移除旧设备":"Device limit reached"):code.includes("entitlement")?(zh()?"请检查会员状态":"Check your membership"):code.includes("revoked")||code==="authentication_required"?(zh()?"登录已失效，请重新登录":"Please sign in again"):code.includes("expired")?t("sync.theCodeIsInvalidExpiredOrHasReached"):(code.includes("password")||code==="invalid_credentials")?t("sync.theEmailOrPasswordIsIncorrect"):t("settings.theChangeIsUnconfirmedYourOriginalChoiceIs"));
  }finally{if(!reads.visible())reads.invalidate();busy.set(false);scope.writing.delete("account");}
 }
 const local=()=>closeDialog();
 draft(scope,"account",()=>name()!==saved()||!!(email()||phone()||otp()||password()||redemption()));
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
  if(scope.active()!=="account")return;
  const timer=setInterval(()=>{if(retry())retry.set(retry()-1);if(redeemWait())redeemWait.set(redeemWait()-1);void poll();},1000);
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
   if(current()&&mode()===action)retry.set(result.retryAfter);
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
  const profile=await call<{displayName:string}>("profile.update",{displayName,expectedDisplayName:saved()});
  if(!current())return;
  saved.set(profile.displayName);
  if(name()===requested){name.set(profile.displayName);editName.set(false);}
 };
 const onlineHub=()=>zh()?"该设备是当前数据中枢，请先切换中枢后再移除":"Switch to another hub before removing the current hub.";
 const offlineHub=()=>zh()?"该中枢当前离线，移除后需重新指定新的数据中枢":"This hub is offline. Select another hub after removal.";
 function hubDetail(device:HubSeat){
  if(device.currentHub)return " · "+(device.online?onlineHub():offlineHub());
  return device.online===undefined?"":" · "+(device.online?(zh()?"在线":"Online"):(zh()?"离线":"Offline"));
 }
 function seatDetail(id:string,platform:string,lastActiveAt:string,peers:string[]){
  return [platform,t("sync.deviceLastActive",localTime(lastActiveAt,scope.locale())), "#"+installationCode(id,peers)].join(" · ");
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
   const code=String(reason);
   if(code.includes("rate"))redeemWait.set(Number(code.match(/\d+$/)?.[0])||60);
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
     return <View role="tab" focusable class="flex-row items-center justify-center flex-1" style={{height:38,gap:6,borderBottomWidth:2,borderColor:active()?theme().accent:theme()["border-soft"]}} onPress={()=>switchMode(tabMode(key))}>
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
 return <View style={{gap:12}}>
  {signed()&&<Group title={t("account.basics")}>
   <Row first avatar={!editName()} bold title={editName()?t("workbench.displayName"):name()||account()?.account?.emailLabel}>
    {editName()?<><Field label={t("workbench.displayName")} value={name()} set={name.set} bind={bind("name")} error={problem("name")}/><Button label={zh()?"保存":"Save"} disabled={busy()||name()===saved()} press={()=>perform(saveName)}/><Button label={t("workbench.cancel")} press={()=>{name.set(saved());editName.set(false);}}/></>:<Button icon="reeflat-rename" label={t("workbench.editDisplayName")} press={()=>editName.set(true)}/>}
   </Row>
   <Row title={t("account.publicId")} code={account()?.account?.accountId}><Button label={t("account.copy")} press={()=>copyText(scope.locale(),account()!.account!.accountId)}/></Row>
  </Group>}
  <Group title={t("account.security")}>
   {!!account()&&!signed()&&!limit()&&signIn()}
   {!!limit()&&<>
    <Row first title={t("sync.chooseDeviceToSignOut")} detail={t("account.installationCount",limit()!.devices.length)}/>
    {limit()!.devices.map(device=>{
     const detail=seatDetail(device.id,device.platform,device.lastSeenAt,limit()!.devices.map(installation=>installation.id));
     return <Row title={device.displayName} detail={detail+hubDetail(device)}><Button disabled={!!device.currentHub&&!!device.online||busy()||!!limit()?.pendingDeviceId&&limit()?.pendingDeviceId!==device.id} label={t("account.replaceSeat")} press={()=>confirm(t("account.replaceSeat"),device.displayName+" · "+detail,device.currentHub?offlineHub():t("account.replaceSeatConfirm"),"login.replace",{deviceId:device.id})}/></Row>;
    })}
    <Button label={t("account.cancelAction")} press={()=>perform(async()=>{await call("login.cancel");await complete();})}/>
   </>}
   {signed()&&<>
    <Row first title={t("sync.signInMethods")}/>

    {methods()?.identities.map(identity=><Row title={identity.label||identity.provider}><Button disabled={!identity.canUnbind||busy()} label={t("account.unlink")} press={()=>confirm(t("account.unlink"),identity.label||identity.provider,t("account.unlinkConfirm"),"identity.unlink",{identityId:identity.identityId})}/></Row>)}
    <View class="flex-row">{alternative("link-email",t("sync.linkEmail"))}{alternative("link-phone",t("sync.linkPhone"))}{alternative("link-wechat",t("sync.linkWechat"))}</View>
    {linking()&&signIn()}

   </>}
   {!!error()&&!invalid()&&<Row title={error()}><Button label={t("settings.checkState")} press={()=>perform(refresh)}/></Row>}
  </Group>
  {!signed()?<>{["account.membership","account.devices","account.redemption"].map(key=><Group title={t(key)}><View style={{paddingVertical:14}}><Row first title={t("account.requires")}/></View></Group>)}
   <Button variant="text" label={t("account.local")} press={local}/></>:<>
   <Group title={t("account.membership")}>
    <Row first title={t(account()?.account?.membershipState==="permanent"?"sync.membershipPermanent":account()?.account?.membershipState==="expired"?"sync.membershipExpired":account()?.account?.expiresAt?"sync.membershipTermUntil":"sync.membershipNone",localTime(account()?.account?.expiresAt,scope.locale()))}><Button variant="text" label={t("settings.refreshAccess")} disabled={busy()} press={()=>perform(async()=>{await call("refresh");await refresh();})}/></Row>
    {history()?.grants.map(grant=><Row title={t(grant.entitlementKey==="official_cloud_hub"?"account.cloudHub":"account.benefit")} detail={[grant.status,grant.endsAt&&localTime(grant.endsAt,scope.locale())].filter(Boolean).join(" · ")}/>)}
   </Group>
   <Group title={t("account.devices")}>
    {!!deviceNotice()&&<DeviceNotice scope={scope} text={deviceNotice()} busy={busy()} refresh={()=>perform(refresh)}/>}
    {(["installations","sessions","workspaceDevices"] as const).map((key,index)=><Row first={!index} title={t(["account.currentDevice","account.currentSession","account.workspace"][index])}><Label small text={(key==="sessions"?currentSessionDetail(devices()?.sessions??[],devices()?.installations??[],scope.locale(),t("account.signedIn")):devices()?.[key].find(device=>device.current)?.label||devices()?.[key].find(device=>device.current)?.platform)||t("account.unknown")}/></Row>)}
    {devices()&&<Row title={t("account.installationCount",devices()!.installations.length)}/>}
    {hubs()?.pending&&<Label text={zh()?"正在核对数据并切换中枢…":"Verifying the new hub…"}/>}
    {devices()?.installations.map(device=>{
     const detail=seatDetail(device.installationId,device.platform,device.lastActiveAt,devices()!.installations.map(installation=>installation.installationId));
     return <Row title={device.label||device.platform} detail={(device.current?t("account.currentDevice")+" · ":"")+detail+hubDetail(device)}>{hubs()?.candidates.some(row=>row.id===device.installationId)&&<Button disabled={busy()||!!hubs()?.pending} label={zh()?"切为中枢":"Use as hub"} press={()=>perform(()=>switchHub(device))}/>}{!device.current&&<Button disabled={!!device.currentHub&&!!device.online} label={t("account.releaseSeat")} press={()=>confirm(t("account.releaseSeat"),(device.label||device.platform)+" · "+detail,device.currentHub?offlineHub():t("account.releaseSeatConfirm"),"installation.release",{installationId:device.installationId,...(device.currentHub?{confirmHub:"offline"}:{})})}/>}</Row>;
    })}
    <Row title={t("account.activeSessions",devices()?.sessions.length??0)}/>
    <Button label={t("sync.signOut")} press={()=>confirm(t("sync.signOut"),account()?.account?.emailLabel??"Reeflat",t("account.signOutConfirm"),"logout")}/>
    {devices()?.sessions.map(session=><Row title={session.current?t("account.currentSession"):devices()?.installations.find(device=>device.installationId===session.installationId)?.label||t("account.unknown")} detail={localTime(session.lastActiveAt,scope.locale())}/>)}
    {devices()?.workspaceDevices.map(device=><Row title={device.label||device.platform} detail={[device.platform,localTime(device.lastActiveAt,scope.locale())].filter(Boolean).join(" · ")}>{!device.current&&<Button label={t("account.revokeBinding")} press={()=>confirm(t("account.revokeBinding"),device.label,t("account.revokeBindingConfirm"),"workspace-device.revoke",{deviceId:device.deviceId})}/>}</Row>)}
   </Group>
   {(account()?.redemptionAvailable||!!history()?.redemptions.length)&&<Group title={t("account.redemption")}>
    {account()?.redemptionAvailable&&<Row first><Field autoCorrect={false} secret limit={64} label={t("sync.redemptionCode")} value={redemption()} set={redemption.set}/><Button label={redeemWait()?redeemWait()+" s":t("sync.redeemCode")} disabled={busy()||!redemption().trim()||!!redeemWait()} press={()=>perform(redeem)}/></Row>}
    {!!notice()&&<Row title={notice()}/>}
    {history()?.redemptions.map(item=><Row title={t(item.entitlementKey==="official_cloud_hub"?"account.cloudHub":"account.benefit")} detail={localTime(item.redeemedAt,scope.locale())}/>)}
   </Group>}
  </>}
 </View>;
}
