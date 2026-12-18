import {translate} from '../../../packages/i18n/messages.mts';
import {useEffect,useEffectEvent,useId,useReducer,useRef,useState,type FormEvent} from 'react';
import {OperationError} from '@reeflat/contracts';
import {DialogTrigger,type DialogControl} from '../../../sdk/plugin/dialog-react';
import {Icon} from '../../../sdk/plugin/icons-react';
import {SettingsGroup} from './SettingsGroup';
import {AccountDisplayName} from './AccountDisplayName';
import {mobileHost} from './mobile';
import {tauriHost} from './tauri-host';
import {nativeInvoke} from './native';
import {syncDevicePlatform,type SyncAccountState} from './sync-client';

const minimumNewPasswordLength=8;
const accountStatusInterval=30_000;

type Mode='email'|'email-login'|'register'|'recover'|'phone'|'wechat'|'link-email'|'link-phone'|'link-wechat';
const actionKey={email:'passwordSignIn','email-login':'emailCodeSignIn',register:'register',recover:'recover',phone:'phoneSignIn',wechat:'wechatSignIn','link-email':'bindEmail','link-phone':'bindPhone','link-wechat':'bindWechat'} as const;
type Identity={identityId:string;provider:'email'|'phone'|'wechat';label:string;verified:boolean;verifiedAt:string|null;canUnbind:boolean};
type AccountDevice={platform:string;label:string;lastActiveAt:string;current:boolean};
type Devices={
 installations:(AccountDevice&{installationId:string})[];
 sessions:{installationId:string|null;lastActiveAt:string;current:boolean}[];
 workspaceDevices:(AccountDevice&{deviceId:string})[];
};
type Methods={identities:Identity[];actions:Partial<Record<typeof actionKey[Mode],boolean>>;summary?:{installation:string;session:string};email:boolean;phone:boolean;wechat:boolean;linked:{email:string;phone:string;wechat:boolean}|null};
type Scan={uri:string;code:string;expiresAt:string};
type DeviceLimit={limit:number;devices:{id:string;displayName:string;platform:string;lastSeenAt:string}[];pendingDeviceId?:string};
type Coverage={state:'none'|'permanent'|'term_active'|'term_expired';endsAt:string|null};
type EntitlementKey='self_hosted_sync'|'official_cloud_hub';
type History={
 effectiveAccess:{selfHostedSync:Coverage;officialCloudHub:Coverage};
 grants:{grantId:string;entitlementKey:EntitlementKey;endsAt:string|null;status:'active'|'expired'|'revoked';sourceType:'redemption'|'admin_grant'|'migration_backfill'}[];
 redemptions:{redemptionId:string;entitlementKey:EntitlementKey;grantType:'permanent'|'term';redeemedAt:string}[];
};
const entitlementLabel=(key:EntitlementKey,zh:boolean)=>translate(zh,key==='official_cloud_hub'?'account.cloudHub':'account.benefit');
type RedemptionReply={status?:SyncAccountState;redemption:{replayed:boolean};authorizationPending:boolean};
type Props={
 value:SyncAccountState;context?:string;locale:'zh'|'en';busy:boolean;blocked:boolean;active?:boolean;joining?:boolean;
 onAccountChange:(value:SyncAccountState)=>void;
};

function failure(code:string,zh:boolean){
 switch(code){
  case 'invalid_credentials':return translate(zh, "sync.theEmailOrPasswordIsIncorrect");
  case 'account_not_registered':return translate(zh, "sync.accountNotRegistered");
  case 'account_unavailable':return translate(zh, "sync.accountUnavailable");
  case 'account_code_invalid':return translate(zh, "sync.theCodeIsInvalidExpiredOrHasReached");
  case 'account_busy':return translate(zh, "sync.tooManyRequestsTryAgainShortly");
  case 'account_last_login_method':return translate(zh,'account.lastMethod');
  case 'account_identity_conflict':return translate(zh, "sync.thisMethodIsLinkedAlreadyUseItTo");
  case 'account_login_expired':return translate(zh, "sync.theScanExpiredGenerateANewCode");
  case 'account_email_unavailable':return translate(zh, "sync.emailDeliveryIsCurrentlyUnavailable");
  case 'account_sms_unavailable':return translate(zh, "sync.smsDeliveryIsCurrentlyUnavailable");
  case 'account_wechat_unavailable':return translate(zh, "sync.wechatSignInIsCurrentlyUnavailable");
  case 'device_replacement_expired':return translate(zh, "sync.deviceReplacementExpired");
  case 'device_upgrade_required':return translate(zh, "sync.deviceUpgradeRequired");
  case 'authentication_required':return translate(zh, "sync.yourSessionExpiredSignInAgain");
  case 'conflict':return translate(zh, "sync.theAccountNoLongerMatchesThisDataSpace");
  case 'invalid_argument':return translate(zh, "sync.checkTheEmailPhoneNumberAndPassword");
  case 'unknown':return translate(zh, "sync.theResultHasNotBeenConfirmed");
  default:return translate(zh, "sync.theAccountServiceIsCurrentlyUnavailable");
 }
}
function redemptionMessage(code:string,zh:boolean){
 switch(code){
  case 'confirmed':return translate(zh,'sync.redemptionConfirmed');
  case 'replayed':return translate(zh,'sync.redemptionReplayed');
  case 'authorization_pending':return translate(zh,'sync.redemptionAuthorizationPending');
  case 'refresh_pending':return translate(zh,'sync.redemptionRefreshPending');
  case 'membership_permanent':return translate(zh,'sync.membershipPermanentNoCode');
  case 'membership_expiry_out_of_range':return translate(zh,'sync.membershipExpiryOutOfRange');
  case 'redemption_disabled':return translate(zh,'sync.redemptionUnavailable');
  case 'redemption_code_unavailable':
  case 'invalid_argument':return translate(zh,'sync.redemptionCodeUnavailable');
  case 'redemption_rate_limited':return translate(zh,'sync.redemptionRateLimited');
  case 'account_service_unavailable':
  case 'unknown':return translate(zh,'sync.redemptionRetrySameCode');
  default:return failure(code,zh);
 }
}
function accountSelfServiceWritable(){return mobileHost||tauriHost;}
function AccountConfirm({zh,label,detail,disabled,onConfirm}:{zh:boolean;label:string;detail:string;disabled:boolean;onConfirm:()=>Promise<void>}){
 const control=useRef<DialogControl>(null);
 const [working,setWorking]=useState(false),[error,setError]=useState('');
 return <DialogTrigger label={label} variant="text" control={control} disabled={disabled}
  onActivate={()=>setError('')} options={{width:420,initialFocus:'[data-rf-command="account-cancel"]',beforeClose:()=>!working}}
  content={()=> <div data-rf-part="account-form">
    <p>{detail}</p>
    {error&&<p role="alert">{failure(error,zh)}</p>}
    <button type="button" data-rf-variant="ghost" data-rf-command="account-cancel" disabled={working}
     onClick={()=>control.current?.close()}>{translate(zh,'account.cancelAction')}</button>
    <button type="button" data-rf-variant="primary" data-rf-tone="danger" disabled={working}
     onClick={()=>{setWorking(true);void onConfirm().then(()=>{setWorking(false);requestAnimationFrame(()=>control.current?.close());},
      cause=>{setWorking(false);setError(cause instanceof OperationError?cause.code:'unknown');});}}>{label}</button>
  </div>}>{label}</DialogTrigger>;
}


function AccountDeviceReplacement({challenge,locale,inactive,active,pending,error,replace,cancel,retry}:{
 challenge:DeviceLimit|null;locale:Props['locale'];inactive:boolean;active:boolean;pending:string;error:string;
 replace:(deviceId:string)=>void;cancel:()=>void;retry:()=>void;
}){
 const zh=locale==='zh',id=useId(),heading=useRef<HTMLHeadingElement>(null);
 const [selectedDeviceId,setSelectedDeviceId]=useState('');
 const lockedDeviceId=challenge?.pendingDeviceId;
 const deviceId=lockedDeviceId??(challenge?.devices.some(device=>device.id===selectedDeviceId)?selectedDeviceId:'');
 useEffect(()=>{if(active)heading.current?.focus();},[active]);
 return <div data-rf-part="account-signin">
  <form data-rf-part="account-form" data-rf-layout="account-replacement" aria-labelledby={id} onSubmit={event=>{
   event.preventDefault();
   if(!inactive&&deviceId)replace(deviceId);
  }}>
   <h3 id={id} ref={heading} tabIndex={-1}>{challenge?
    translate(zh,"sync.deviceLimitReached",[challenge.limit]):translate(zh,"sync.deviceReplacement")}</h3>
   {challenge&&<fieldset data-rf-part="account-replacement-devices" disabled={inactive||!!lockedDeviceId}>
    <legend data-rf-ui="help">{translate(zh,"sync.chooseDeviceToSignOut")}</legend>
    {challenge.devices.map(device=>{
     const lastSeen=Date.parse(device.lastSeenAt);
     return <label key={device.id}>
      <input name={id+'-device'} type="radio" checked={deviceId===device.id} onChange={()=>setSelectedDeviceId(device.id)}/>
      <span>
       <strong>{device.displayName||translate(zh,"sync.unnamedDevice")}</strong>
       <span data-rf-ui="help">
        <span>{syncDevicePlatform(device.platform)}</span>
        {Number.isFinite(lastSeen)&&<time dateTime={device.lastSeenAt}>{translate(zh,"sync.deviceLastActive",[
         new Date(lastSeen).toLocaleString(zh?'zh-CN':'en',{dateStyle:'medium',timeStyle:'short'})
        ])}</time>}
       </span>
      </span>
     </label>;
    })}
   </fieldset>}
   {(error||lockedDeviceId&&pending!=='device-replace')&&
    <div data-rf-part="account-feedback"><p role="alert">{failure(error||'unknown',zh)}</p></div>}
   {challenge
    ? <button type="submit" data-rf-variant="primary" disabled={inactive||!deviceId} aria-busy={pending==='device-replace'}>
       {pending==='device-replace'?translate(zh,"sync.working"):lockedDeviceId?
        translate(zh,"sync.continueOriginalRequest2"):translate(zh,"sync.removeDeviceAndSignIn")}
      </button>
    : <button type="button" data-rf-variant="primary" disabled={inactive} onClick={retry}>
       {inactive?translate(zh,"sync.loading"):translate(zh,"sync.checkDeviceList")}
      </button>}
   <button type="button" data-rf-variant="text" disabled={inactive||!!lockedDeviceId} onClick={cancel}>
    {translate(zh,"sync.cancelDeviceSignIn")}
   </button>
  </form>
 </div>;
}

export function SyncAccount({value,context,locale,busy,blocked,active=true,joining=false,onAccountChange}:Props){
 const zh=locale==='zh',id=useId(),managed=Boolean(value.portal),signedIn=value.signedIn;
 const scope=(context??'')+'|'+(value.account?.accountId??'');
 const [selectedMode,setMode]=useState<Mode|null>(null);
 const [email,setEmail]=useState(''),[phone,setPhone]=useState('');
 const [password,setPassword]=useState(''),[code,setCode]=useState(''),[error,setError]=useState('');
 const [pending,setPending]=useState(''),[sent,setSent]=useState<{mode:Mode;recipient:string;retryAt:number}>(),[now,setNow]=useState(Date.now);
 const [methods,setMethods]=useState<{scope:string;value:Methods}>(),[methodsFailed,setMethodsFailed]=useState(false),[methodsRevision,refreshMethods]=useState(0);
 const status=methods?.scope===scope&&!methodsFailed?methods.value:undefined;
 const offered=(method:Mode)=>value.supported&&Boolean(context)&&(managed?status?.actions?.[actionKey[method]]===true:method==='email');
 const defaultMode:Mode=offered('email')?'email':offered('email-login')?'email-login':offered('phone')?'phone':offered('wechat')?'wechat':'email';
 const mode=selectedMode??(signedIn?null:defaultMode);
 const [copied,setCopied]=useState<'copied'|'copyFailed'>();
 const [deviceState,setDeviceState]=useState<{scope:string;value?:Devices}>();
 const [deviceRevision,refreshDevices]=useReducer((key:number)=>key+1,0);
 const devices=deviceState?.scope===scope?deviceState.value:undefined;
 const [historyState,setHistory]=useState<{scope:string;value?:History}>();
 const [historyRevision,refreshHistory]=useReducer((key:number)=>key+1,0);
 const history=historyState?.scope===scope?historyState.value:undefined;
 useEffect(()=>{
  if(!signedIn||!active||!context||!managed)return;
  let current=true;
  void nativeInvoke<History>('platform.account.grants.read',{context}).then(value=>{
   if(current)setHistory({scope,value});
  },()=>{if(current)setHistory({scope});});
  return()=>{current=false;};
 },[scope,signedIn,active,context,managed,historyRevision]);
 useEffect(()=>{
  if(!signedIn||!active||!context||!managed)return;
  let current=true;
  void nativeInvoke<Devices>('platform.account.devices.read',{context}).then(value=>{
    if(current)setDeviceState({scope,value});
  },()=>{if(current)setDeviceState({scope});});
  return()=>{current=false;};
 },[scope,signedIn,active,context,managed,deviceRevision]);
 const [spaceBinding,setSpaceBinding]=useState<'associated'|'noBinding'|'unknown'>('unknown');
 useEffect(()=>{let current=true;setSpaceBinding('unknown');
  if(signedIn&&active&&context)void nativeInvoke<{role?:string;location?:unknown}>('platform.sync.connection.read',{context}).then(v=>{
   if(current)setSpaceBinding(v.role==='local'?'noBinding':v.role==='hub'||v.role==='client'&&v.location?'associated':'unknown');
  }).catch(()=>{});
  return()=>{current=false;};
 },[scope,signedIn,active,context]);
 const [scan,setScan]=useState<Scan>();
 const scanReturn=useRef<{mode:Mode|null;focus:HTMLElement|null}>({mode:null,focus:null});
 const [deviceLimit,setDeviceLimit]=useState<DeviceLimit|null>();
 const [redemptionFeedback,setRedemptionFeedback]=useState<{code:string;confirmed:boolean}>();
 const [redemptionRetryAt,setRedemptionRetryAt]=useState(0);
 const working=useRef(false),lastScope=useRef(scope),actionRevision=useRef(0);
 const changed=useEffectEvent(onAccountChange);
 const [statusRevision,checkStatus]=useReducer((revision:number)=>revision+1,0);

 useEffect(()=>{
  if(!signedIn||!active||!context)return;
  let current=true,refreshing=false;
  const refresh=(requested=false)=>{
   if(refreshing||!requested&&(document.hidden||working.current))return;
   refreshing=true;
   const revision=actionRevision.current;
   void nativeInvoke<SyncAccountState>('platform.account.status',{context}).then(account=>{
    if(current&&revision===actionRevision.current&&(requested||!account.signedIn))changed(account);
   }).catch(()=>{
    if(current&&requested&&revision===actionRevision.current)setError('unknown');
   }).finally(()=>{refreshing=false;});
  };
  if(statusRevision)refresh(true);
  if(!managed)return()=>{current=false;};
  const onVisible=()=>refresh();
  const timer=window.setInterval(onVisible,accountStatusInterval);
  window.addEventListener('focus',onVisible);
  document.addEventListener('visibilitychange',onVisible);
  return()=>{
   current=false;window.clearInterval(timer);
   window.removeEventListener('focus',onVisible);
   document.removeEventListener('visibilitychange',onVisible);
  };
 },[statusRevision,signedIn,active,context,managed,scope]);

 useEffect(()=>{
  lastScope.current=scope;
  setMode(null);
  setPassword('');setCode('');setSent(undefined);setScan(undefined);setError('');setDeviceLimit(undefined);
  setRedemptionFeedback(undefined);setRedemptionRetryAt(0);
 },[scope,signedIn]);

 useEffect(()=>{
  if(!redemptionRetryAt)return;
  const tick=()=>{
   const time=Date.now();
   setNow(time);
   if(time>=redemptionRetryAt)setRedemptionRetryAt(0);
  };
  const timer=window.setInterval(tick,1000);
  tick();
  return()=>window.clearInterval(timer);
 },[redemptionRetryAt]);

 useEffect(()=>{
  if(!active||!context||!managed)return;
  let current=true;
  const revision=actionRevision.current;
  void nativeInvoke<DeviceLimit|null>('platform.account.login.limit.status',{context}).then(challenge=>{
   if(current&&!working.current&&revision===actionRevision.current&&challenge){
    setDeviceLimit(challenge);
    if(signedIn)checkStatus();
   }
  }).catch(()=>{});
  return()=>{current=false;};
 },[active,context,managed,scope,signedIn]);

 useEffect(()=>{
  if(!active||!context||!managed)return;
  let current=true;
  setMethodsFailed(false);
  void nativeInvoke<Methods>('platform.account.methods',{context}).then(result=>{
   if(!current)return;
   setMethods({scope,value:result});
   if(signedIn&&!result.linked)checkStatus();
  },cause=>{
   if(!current)return;
   if(signedIn&&cause instanceof OperationError&&cause.code==='authentication_required')checkStatus();
   else setMethodsFailed(true);
  });
  return()=>{current=false;};
 },[active,context,managed,scope,signedIn,methodsRevision]);

 useEffect(()=>{
  if(!active||!sent||mode!==sent.mode)return;
  setNow(Date.now());
  if(sent.retryAt<=Date.now())return;
  const timer=window.setInterval(()=>{const time=Date.now();setNow(time);if(time>=sent.retryAt)window.clearInterval(timer);},1000);
  return()=>window.clearInterval(timer);
 },[active,sent,mode]);

 const readDeviceLimit=async(context:string,failureCode='',canceled=false)=>{
  const challenge=await nativeInvoke<DeviceLimit|null>('platform.account.login.limit.status',{context});
  if(lastScope.current!==scope)return;
  if(challenge){
   setDeviceLimit(challenge);setError(failureCode);
   return;
  }
  const account=await nativeInvoke<SyncAccountState>('platform.account.status',{context});
  if(lastScope.current!==scope)return;
  if(account.signedIn||canceled)complete(account);
  else{
   setDeviceLimit(undefined);setCode('');setSent(undefined);setError('device_replacement_expired');
  }
 };
 const showDeviceLimit=async(context:string)=>{
  setDeviceLimit(null);setError('');
  try{await readDeviceLimit(context);}catch{
   if(lastScope.current===scope)setError('unknown');
  }
 };
 const pollFailure=useEffectEvent((context:string,cause:unknown)=>{
  const failureCode=cause instanceof OperationError?cause.code:'unknown';
  setScan(undefined);
  if(failureCode==='device_limit_reached'){
   actionRevision.current++;
   setPending('device-list');
   void showDeviceLimit(context).finally(()=>setPending(''));
  }else setError(failureCode);
 });

 useEffect(()=>{
  if(!active||!context||!scan)return;
  let current=true,timer:number;
  const poll=async()=>{
   if(Date.now()>=Date.parse(scan.expiresAt)){setError('account_login_expired');setScan(undefined);return;}
   try{
    const result=await nativeInvoke<SyncAccountState|{pending:true}>('platform.account.browser.poll',{context,code:scan.code});
    if(!current)return;
    if('pending' in result)timer=window.setTimeout(poll,2500);
    else{setScan(undefined);setMode(null);changed(result);refreshMethods(key=>key+1);}
   }catch(cause){if(current)pollFailure(context,cause);}
  };
  timer=window.setTimeout(poll,2500);
  return()=>{current=false;window.clearTimeout(timer);};
 },[active,context,scan]);

 const run=async(kind:string,work:(context:string)=>Promise<void>)=>{
  if(!context||working.current||busy||blocked)return;
  actionRevision.current++;
  working.current=true;setPending(kind);setError('');
  try{await work(context);}catch(cause){
   if(lastScope.current===scope){
    const failureCode=cause instanceof OperationError?cause.code:'unknown';
    if(failureCode==='device_limit_reached')await showDeviceLimit(context);
    else if(kind==='device-replace'||kind==='device-cancel'){
     try{await readDeviceLimit(context,failureCode,kind==='device-cancel');}
     catch{if(lastScope.current===scope)setError(failureCode);}
    }else{
     setError(failureCode);
     if(signedIn&&failureCode==='authentication_required')checkStatus();
    }
   }
  }
  finally{working.current=false;setPending('');}
 };
 const linked=status?.linked;
 const inactive=busy||blocked||pending!=='';
 const phoneMode=mode==='phone'||mode==='link-phone',linking=mode?.startsWith('link-');
 const passwordless=phoneMode||mode==='email-login';
 const qr=mode==='wechat'||mode==='link-wechat';
 const inputValue=phoneMode?phone:email,recipient=inputValue.trim();
 const alreadySent=sent?.mode===mode&&sent?.recipient===recipient;
 const waiting=alreadySent?Math.max(0,Math.ceil((sent.retryAt-now)/1000)):0;
 const needsCode=mode!==null&&mode!=='email'&&!qr;
 const channel=phoneMode?'phone':qr?'wechat':'email';
 const serviceDisabled=!mode||!offered(mode);
 const disabled=serviceDisabled||inactive;

 const startScan=()=>void run('scan',async context=>{
  const result=await nativeInvoke<Scan>('platform.account.wechat.start',{context,action:signedIn?'manage':'signin',language:locale});
  if(lastScope.current===scope)setScan(result);
 });
 const choose=(next:Mode|null)=>{
  if(inactive)return;
  const opensScan=next==='wechat'||next==='link-wechat';
  const returnsFromScan=qr&&next===scanReturn.current.mode;
  if(opensScan&&!qr)scanReturn.current={mode,focus:document.activeElement instanceof HTMLElement?document.activeElement:null};
  setMode(next);setError('');setScan(undefined);
  if(returnsFromScan){requestAnimationFrame(()=>scanReturn.current.focus?.focus());}
  else if(!opensScan){setCode('');setPassword('');}

 };
 const complete=(next:SyncAccountState)=>{
  setPassword('');setCode('');setSent(undefined);setError('');setScan(undefined);setMode(null);setDeviceLimit(undefined);
  if(next.signedIn&&signedIn)refreshMethods(key=>key+1);
  onAccountChange(next);
 };
 const replaceDevice=(deviceId:string)=>void run('device-replace',async context=>{
  setDeviceLimit(challenge=>challenge?{...challenge,pendingDeviceId:deviceId}:challenge);
  const next=await nativeInvoke<SyncAccountState>('platform.account.login.replace',{context,deviceId});
  if(lastScope.current===scope)complete(next);
 });
 const cancelDeviceSignIn=()=>void run('device-cancel',async context=>{
  const next=await nativeInvoke<SyncAccountState>('platform.account.login.cancel',{context});
  if(lastScope.current===scope)complete(next);
 });
 const submit=(event:FormEvent<HTMLFormElement>)=>{
  event.preventDefault();
  if(disabled||error==='unknown'||!mode||needsCode&&(!alreadySent||!(/^[0-9]{6}$/.test(code))))return;
  void run('submit',async context=>{
   const result=mode==='email'
    ? await nativeInvoke<SyncAccountState>('platform.account.login',{context,email:recipient,password})
    : await nativeInvoke<SyncAccountState>('platform.account.code.verify',{context,action:mode,recipient,code,password:passwordless?'':password});
   if(lastScope.current===scope)complete(result);
  });
 };
 const sendCode=()=>void run('send',async context=>{
  if(!mode||disabled)return;
  const result=await nativeInvoke<{retryAfter:number}>('platform.account.code.send',{context,action:mode,recipient});
  if(lastScope.current===scope){const time=Date.now();setNow(time);setCode('');setSent({mode,recipient,retryAt:time+result.retryAfter*1000});}
 });
 const accountAction=(action:'refresh'|'logout'|'status')=>void run(action,async context=>{
  const result=await nativeInvoke<SyncAccountState>('platform.account.'+action,{context}).catch(async cause=>{
   if(action==='logout'){
    const known=await nativeInvoke<SyncAccountState>('platform.account.status',{context}).catch(()=>undefined);
    if(known&&!known.signedIn)return known;
   }
   throw cause;
  });
  if(lastScope.current!==scope)return;
  if(action==='refresh')refreshHistory();
   if(action==='refresh'&&redemptionFeedback?.confirmed){
   setRedemptionFeedback({code:result.authorizationPending?'authorization_pending':'confirmed',confirmed:true});
  }
  if(action==='status'&&result.signedIn===signedIn){
   refreshMethods(key=>key+1);
   onAccountChange(result);
   setError('unknown');
   return;
  }
  complete(result);
 });
 const redeemMembership=(event:FormEvent<HTMLFormElement>)=>{
  event.preventDefault();
  const form=event.currentTarget,accountId=value.account?.accountId;
  const redemptionCode=new FormData(form).get('redemptionCode');
  if(!accountId||inactive||redemptionRetryAt||typeof redemptionCode!=='string'||!redemptionCode.trim())return;
  void run('redeem',async context=>{
   setRedemptionFeedback(undefined);
   try{
    const result=await nativeInvoke<RedemptionReply>('platform.account.entitlement.redeem',{context,accountId,code:redemptionCode});
    form.reset();
    if(lastScope.current!==scope)return;
    setRedemptionFeedback({code:!result.status?'refresh_pending':result.authorizationPending?'authorization_pending':result.redemption.replayed?'replayed':'confirmed',confirmed:true});
    if(result.status)onAccountChange(result.status);
     refreshHistory();
   }catch(cause){
    if(lastScope.current!==scope)return;
    const code=cause instanceof OperationError?cause.code:'unknown';
    const details=cause instanceof OperationError?cause.result:undefined;
    const waitSeconds=code==='redemption_rate_limited'&&details&&typeof details==='object'&&'retryAfter' in details&&
     Number.isSafeInteger(details.retryAfter)&&Number(details.retryAfter)>0&&Number(details.retryAfter)<=86400?Number(details.retryAfter):undefined;
    if(waitSeconds)setRedemptionRetryAt(Date.now()+waitSeconds*1000);
    setRedemptionFeedback({code,confirmed:false});
   }
  });
 };

 const emailLabel=translate(zh, "sync.email"),phoneLabel=translate(zh, "sync.mobileNumber"),register=translate(zh, "sync.createAnAccount");
 const tabMode=mode==='email'||mode==='email-login'||mode==='phone'||mode==='wechat';
 const title=mode==='register'?register:mode==='recover'?(translate(zh, "sync.resetPassword")):
  (translate(zh, "sync.signInToReeflat"));
 const feedback=error&&<div data-rf-part="account-feedback"><p role="alert">{failure(error,zh)}</p>
  {error==='unknown'&&<button type="button" data-rf-variant={signedIn?undefined:"text"} onClick={()=>accountAction('status')}>{translate(zh, "sync.checkAccountStatus")}</button>}
 </div>;
 const sendLabel=pending==='send'?(translate(zh, "sync.sending")):waiting>0?
  (translate(zh, "sync.resendInS", [waiting])):alreadySent?(translate(zh, "sync.resendCode")):(translate(zh, "sync.sendCode"));
 const verification=mode&&<div data-rf-part="account-flow" id={signedIn?id+'-binding':undefined}>
  {serviceDisabled&&<p role="status">{!value.supported?
   (translate(zh, "sync.accountServiceIsNotConfiguredInThisBuild")):
   (translate(zh, "sync.thisSignInMethodIsCurrentlyUnavailable"))}</p>}
  {qr?<div data-rf-part="account-qr">
   {scan?<><p role="status">{mobileHost?(translate(zh, "sync.scanInWechatOnAnotherDevice")):
     (translate(zh, "sync.scanInWechatAndConfirmAuthorization"))}</p>
    <iframe title={translate(zh, "sync.wechatAuthorizationCode")}
     src={scan.uri} sandbox="allow-scripts allow-same-origin allow-forms" referrerPolicy="no-referrer"/></>:
    <button type="button" data-rf-variant="primary" disabled={disabled||error==='unknown'} onClick={startScan}>
     {pending==='scan'?(translate(zh, "sync.openingWechatAuthorization")):(translate(zh, "sync.generateAgain"))}
    </button>}
    <button type="button" data-rf-variant="text" disabled={inactive} onClick={()=>choose(scanReturn.current.mode)}>{translate(zh,'sync.backToSignIn')}</button>
  </div>:<form data-rf-part="account-form" onSubmit={submit}>
   <div data-rf-ui="field">
    <label htmlFor={id+'-recipient'}>{phoneMode?phoneLabel:emailLabel}</label>
    <input id={id+'-recipient'} type={phoneMode?'tel':'email'} autoComplete={phoneMode?'tel':mode==='email'?'username':'email'}
     maxLength={phoneMode?15:254} value={inputValue} required disabled={disabled}
     onChange={event=>{if(phoneMode)setPhone(event.target.value);else setEmail(event.target.value);setCode('');}}/>
   </div>
   {needsCode&&(alreadySent?<div data-rf-ui="field">
    <label htmlFor={id+'-code'}>{translate(zh, "sync.verificationCode")}</label>
    <div data-rf-part="account-code-row">
     <input id={id+'-code'} type="text" inputMode="numeric" autoComplete="one-time-code" pattern="[0-9]{6}" maxLength={6}
      value={code} required disabled={disabled} onChange={event=>setCode(event.target.value)}/>
     <button type="button" data-rf-variant={signedIn?undefined:"text"} disabled={disabled||waiting>0||error==='unknown'} onClick={sendCode}>{sendLabel}</button>
    </div>
   </div>:<button type="button" data-rf-variant="primary" disabled={disabled||!recipient||error==='unknown'} onClick={sendCode}>{sendLabel}</button>)}
   {!passwordless&&(!needsCode||alreadySent)&&<div data-rf-ui="field">
    <div data-rf-part="account-label-row">
     <label htmlFor={id+'-password'}>{mode==='email'?(translate(zh, "sync.password")):(translate(zh, "sync.newPassword"))}</label>
     {mode==='email'&&managed&&offered('recover')&&<button type="button" data-rf-variant="text" disabled={inactive||status?.email===false}
      onClick={()=>choose('recover')}>{translate(zh, "sync.forgotPassword")}</button>}
    </div>
    <input id={id+'-password'} type="password" autoComplete={mode==='email'?'current-password':'new-password'}
     minLength={mode==='email'?undefined:minimumNewPasswordLength} maxLength={mode==='email'?1024:128} value={password} required disabled={disabled}
     aria-describedby={mode==='email'?undefined:id+'-password-help'} onChange={event=>setPassword(event.target.value)}/>
    {mode!=='email'&&<p id={id+'-password-help'}>{translate(zh, "sync.useAtLeastCharacters", [minimumNewPasswordLength])}</p>}
   </div>}
   {(!needsCode||alreadySent)&&<button data-rf-variant="primary" type="submit"
    disabled={disabled||error==='unknown'||!recipient||!passwordless&&!password||needsCode&&!(/^[0-9]{6}$/.test(code))}>
    {pending==='submit'?(translate(zh, "sync.verifying")):mode==='register'?register:mode==='recover'?(translate(zh, "sync.resetPasswordAndSignIn")):
     linking?(translate(zh, "sync.verifyAndLink")):mode==='phone'?(translate(zh, "sync.verifyAndContinue")):
      mode==='email-login'?(translate(zh, "sync.verifyAndSignIn")):(translate(zh, "sync.signIn"))}
   </button>}
  </form>}
  {feedback}
 </div>;
 const manageDevice=(operation:'identity.unlink'|'installation.release'|'workspace-device.revoke',target:string)=>async()=>{
  if(!context||working.current||inactive)throw new Error('request_failed');
  const key=operation==='identity.unlink'?'identityId':operation==='installation.release'?'installationId':'deviceId';
  working.current=true;
  try{
   await nativeInvoke('platform.account.'+operation,{context,[key]:target});
   if(lastScope.current===scope){refreshMethods(v=>v+1);refreshDevices();}
  }finally{working.current=false;}
 };
 const liveDate=(value:string)=>new Date(value).toLocaleString(locale,{dateStyle:'medium',timeStyle:'short'});
 const rows=[
  {channel:'email',title:emailLabel,icon:'reeflat-mail',signIn:offered('email')?'email' as const:'email-login' as const,detail:linked?.email??'',edit:'link-email',bind:translate(zh, "sync.linkEmail")},
  {channel:'phone',title:phoneLabel,icon:'reeflat-phone',signIn:'phone',detail:linked?.phone??'',edit:'link-phone',bind:translate(zh, "sync.linkPhone")},
  {channel:'wechat',title:translate(zh, "sync.wechat"),icon:'reeflat-messages',signIn:'wechat',detail:linked?.wechat?(translate(zh, "sync.linked")):'',edit:'link-wechat',bind:translate(zh, "sync.linkWechat")},
 ] as const;

 const licensed=value.entitlements.includes('selfHostedMultiDevice');
 const effectiveSync=history?.effectiveAccess.selfHostedSync;
 const permanent=effectiveSync?effectiveSync.state==='permanent':value.account?.membership==='permanent';
 const expiry=Date.parse(value.account?.expiresAt??'');
 const membershipState=effectiveSync?.state??value.account?.membershipState;
 const membershipLabel=permanent?translate(zh,'sync.membershipPermanent'):
  membershipState==='term_active'&&Number.isFinite(expiry)?translate(zh,'sync.membershipTermUntil',[
   new Date(expiry).toLocaleString(locale,{dateStyle:'medium',timeStyle:'short'})
  ]):membershipState==='term_expired'?translate(zh,'sync.membershipExpired'):
  membershipState==='none'?translate(zh,'sync.membershipNone'):
  translate(zh,licensed?'sync.multiDeviceAccessGranted':'sync.multiDeviceAccessNotGranted');
 const canRedeem=Boolean(active&&context&&value.redemptionAvailable);
 const redemptionLabel=translate(zh,'sync.redeemMembership');
 const redemptionWait=Math.max(0,Math.ceil((redemptionRetryAt-now)/1000));
 const feedbackMessage=redemptionFeedback&&(redemptionWait?
  translate(zh,'sync.redemptionWaitSeconds',[redemptionWait]):redemptionMessage(redemptionFeedback.code,zh));
 const signedOut=<p data-rf-part="setting-row">{translate(zh,'account.requires')}</p>;
 const access=<span data-rf-part="account-access" data-rf-ui="settings-pill" data-rf-tone={licensed?'success':undefined} role="status">
  {membershipLabel}
 </span>;
 return <div data-rf-part="account-controls" aria-busy={pending!==''}>
  {deviceLimit!==undefined?<AccountDeviceReplacement challenge={deviceLimit} locale={locale} inactive={inactive}
   active={active} pending={pending} error={error} replace={replaceDevice} cancel={cancelDeviceSignIn}
   retry={()=>void run('device-list',readDeviceLimit)}/>:signedIn?<>
   <SettingsGroup title={translate(zh,'account.basics')}><div data-rf-part="setting-row" data-rf-layout="sync-account">
   <div data-rf-part="account-profile">
    <span data-rf-ui="avatar" aria-hidden="true"><Icon name="reeflat-account"/></span>
    {managed&&context?<AccountDisplayName key={scope} context={context} active={active} disabled={inactive} zh={zh} access={null} onSessionExpired={checkStatus}/>:
     <div data-rf-part="account-identity"><strong data-rf-part="account-name">{value.account?.emailLabel||(translate(zh, "sync.reeflatAccount"))}</strong></div>}
   </div>
   </div>
   <div data-rf-part="setting-row"><div><span>{translate(zh,'account.publicId')}</span> <code style={{overflowWrap:'anywhere'}}>{value.account?.accountId}</code></div><button type="button" disabled={!value.account?.accountId} onClick={()=>{if(value.account)void navigator.clipboard.writeText(value.account.accountId).then(()=>setCopied('copied'),()=>setCopied('copyFailed'));}}>{translate(zh,'account.copy')}</button></div>
   {copied&&<p role="status">{translate(zh,copied==='copied'?'account.copied':'account.copyFailed')}</p>}</SettingsGroup>
   <SettingsGroup title={translate(zh,'account.security')}><div data-rf-part="setting-row">
   {managed&&<DialogTrigger label={translate(zh,"sync.signInMethods")} variant="text" disabled={inactive} options={{width:520,beforeClose:()=>!pending}}
    content={<section data-rf-part="settings-editor" data-rf-settings-editor data-rf-sync-controls aria-labelledby={id+'-methods'}>
    <h3 id={id+'-methods'}>{translate(zh, "sync.signInMethods")}</h3>
    {methodsFailed&&!linked?<div data-rf-part="account-feedback"><p role="status">{translate(zh, "sync.couldNotLoadLinkedMethods")}</p>
     <button type="button" onClick={()=>refreshMethods(key=>key+1)}>{translate(zh, "sync.retry")}</button></div>:
     <ul>{rows.map(row=>{const identity=status?.identities.find(value=>value.provider===row.channel);return <li key={row.channel}>
      <div data-rf-part="setting-row" data-rf-layout="account-method">
       <div data-rf-part="account-method-label">
        <Icon name={row.icon}/>
        <span>{row.title}</span>
       </div>
       <div data-rf-part="account-method-actions">
        <span data-rf-part="account-method-status">
         {row.detail&&<Icon name="reeflat-check"/>}
         <span>{row.detail&&!offered(row.signIn)?row.detail+' · '+translate(zh,'account.linkedUnavailable'):row.detail||(linked?(translate(zh, "sync.notLinked")):(translate(zh, "sync.loading")))}</span>
        </span>
        {linked&&!row.detail&&offered(row.edit)&&<button type="button" disabled={inactive}
         aria-label={mode===row.edit?(translate(zh, "sync.collapse", [row.title])):row.bind}
         aria-expanded={mode===row.edit} aria-controls={mode===row.edit?id+'-binding':undefined}
         onClick={()=>choose(mode===row.edit?null:row.edit)}>
          {mode===row.edit?(translate(zh, "sync.collapse2")):(translate(zh, "sync.link"))}
        </button>}
       </div>
      </div>
      {mode===row.edit&&verification}
      {identity&&<div data-rf-part="setting-row">
       <span>{!identity.verified?translate(zh,'account.unverified'):identity.verifiedAt?translate(zh,'account.verifiedAt',[liveDate(identity.verifiedAt)]):translate(zh,'account.verificationTimeUnknown')}</span>
       <AccountConfirm zh={zh} label={translate(zh,'account.unlink')} detail={translate(zh,'account.unlinkConfirm')}
        disabled={!identity.canUnbind||inactive||!accountSelfServiceWritable()}
        onConfirm={manageDevice('identity.unlink',identity.identityId)}/>
      </div>}
     </li>;})}</ul>}
   </section>}>
    {translate(zh,"sync.signInMethods")}
   </DialogTrigger>}

   </div></SettingsGroup>
   <SettingsGroup title={translate(zh,'account.membership')}><div data-rf-part="setting-row">{access}
    <button type="button" data-rf-variant="text" disabled={inactive} onClick={()=>accountAction('refresh')}>{translate(zh, "sync.refreshAccess")}</button></div>
    {licensed&&<p data-rf-part="setting-row">{translate(zh,'sync.multiDeviceAccessGranted')} · {translate(zh,'account.benefit')}</p>}
    {history&&history.effectiveAccess.officialCloudHub.state!=='none'&&<div data-rf-part="setting-row"><span>{translate(zh,'account.cloudHub')}</span><span>{
     history.effectiveAccess.officialCloudHub.state==='permanent'?translate(zh,'sync.membershipPermanent'):
     history.effectiveAccess.officialCloudHub.state==='term_expired'?translate(zh,'sync.membershipExpired'):
     liveDate(history.effectiveAccess.officialCloudHub.endsAt??'')
    }</span></div>}
    {history?.grants.map(grant=><div key={grant.grantId} data-rf-part="setting-row">
     <span>{entitlementLabel(grant.entitlementKey,zh)} · {grant.endsAt?liveDate(grant.endsAt):translate(zh,'sync.membershipPermanent')}</span>
     <span>{translate(zh,grant.status==='active'?'account.active':grant.status==='revoked'?'account.grantRevoked':'sync.membershipExpired')} · {translate(zh,grant.sourceType==='admin_grant'?'account.sourceAdmin':grant.sourceType==='redemption'?'account.sourceRedemption':'account.sourceBackfill')}</span>
    </div>)}
   </SettingsGroup>
   <SettingsGroup title={translate(zh,'account.devices')}>
    <div data-rf-part="setting-row">{translate(zh,'account.installation')}<span>{translate(zh,status?.summary?.installation==='associated'?'account.associated':'account.unknown')}</span></div>
    <div data-rf-part="setting-row">{translate(zh,'account.session')}<span>{translate(zh,status?.summary?.session==='active'?'account.active':'account.unknown')}</span></div>
    <div data-rf-part="setting-row">{translate(zh,'account.workspace')}<span>{translate(zh,spaceBinding==='associated'?'account.associated':spaceBinding==='noBinding'?'account.noBinding':'account.unknown')}</span></div>
    {devices&&<>
     {devices.installations.map(device=><div key={device.installationId} data-rf-part="setting-row">
      <span>{device.platform} {device.label} · {device.current?translate(zh,'account.currentDevice'):liveDate(device.lastActiveAt)}</span>
      {!device.current&&<AccountConfirm zh={zh} disabled={inactive||!accountSelfServiceWritable()} label={translate(zh,'account.releaseSeat')}
       detail={translate(zh,'account.releaseSeatConfirm')} onConfirm={manageDevice('installation.release',device.installationId)}/>}
     </div>)}
     <p data-rf-part="setting-row">{translate(zh,'account.activeSessions',[devices.sessions.length])}</p>
     {devices.sessions.map((session,index)=><div key={index} data-rf-part="setting-row">
      <span>{session.current?translate(zh,'account.currentSession'):translate(zh,'account.session')}</span>
      <time dateTime={session.lastActiveAt}>{liveDate(session.lastActiveAt)}</time>
     </div>)}
     {devices.workspaceDevices.map(device=><div key={device.deviceId} data-rf-part="setting-row">
      <span>{device.platform} {device.label} · {translate(zh,'account.workspace')}</span>
      <AccountConfirm zh={zh} disabled={inactive||!accountSelfServiceWritable()} label={translate(zh,'account.revokeBinding')}
       detail={translate(zh,'account.revokeBindingConfirm')} onConfirm={manageDevice('workspace-device.revoke',device.deviceId)}/>
     </div>)}
    </>}
    {deviceState?.scope===scope&&!devices&&<p data-rf-part="setting-row" role="status">{translate(zh,'account.devicesUnavailable')}</p>}
    <div data-rf-part="setting-row"><AccountConfirm zh={zh} disabled={inactive} label={translate(zh,'sync.signOut')}
     detail={translate(zh,'account.signOutConfirm')} onConfirm={async()=>{if(!context)return;
      const result=await nativeInvoke<SyncAccountState>('platform.account.logout',{context});if(lastScope.current===scope)complete(result);
     }}/></div>
   </SettingsGroup>
   <SettingsGroup title={translate(zh,'account.redemption')}><div data-rf-part="setting-row">    {active&&<span hidden={!canRedeem}>
     <DialogTrigger label={redemptionLabel} variant="text" disabled={inactive}
      options={{width:420,beforeClose:()=>!working.current}}
      onActivate={()=>{if(!redemptionRetryAt)setRedemptionFeedback(undefined);}}
      content={()=><form data-rf-part="account-form" data-rf-sync-controls aria-label={redemptionLabel} onSubmit={redeemMembership} autoComplete="off">
       {canRedeem&&!redemptionFeedback?.confirmed&&<>
        <label>{translate(zh,'sync.redemptionCode')}
         <input name="redemptionCode" type="password" required maxLength={64} disabled={inactive} spellCheck={false} autoComplete="off"/>
        </label>
        <button type="submit" data-rf-variant="primary" disabled={inactive||!!redemptionRetryAt}>
         {translate(zh,pending==='redeem'?'sync.working':'sync.redeemCode')}
        </button>
       </>}
       {feedbackMessage&&<p role={redemptionFeedback?.confirmed?'status':'alert'}>{feedbackMessage}</p>}
      </form>}>
      {redemptionLabel}
     </DialogTrigger>
    </span>}
   </div>
   {redemptionFeedback?.confirmed&&feedbackMessage?<p data-rf-ui="help" role="status">{feedbackMessage}</p>:
    !value.redemptionAvailable&&<p data-rf-ui="help">{translate(zh,'sync.redemptionUnavailable')}</p>}
   {history?history.redemptions.length?history.redemptions.map(record=><div key={record.redemptionId} data-rf-part="setting-row">
    <span>{entitlementLabel(record.entitlementKey,zh)} · {translate(zh,record.grantType==='permanent'?'sync.membershipPermanent':'account.grantTerm')}</span>
    <span><time dateTime={record.redeemedAt}>{liveDate(record.redeemedAt)}</time> · {translate(zh,'account.redeemed')}</span>
   </div>):<p data-rf-part="setting-row">{translate(zh,'account.historyEmpty')}</p>:
    historyState?.scope===scope?<p data-rf-part="setting-row" role="status">{translate(zh,'account.historyUnavailable')}</p>:null}</SettingsGroup>
   {!mode&&feedback}
  </>:<>
   <SettingsGroup title={translate(zh,'account.security')}><div data-rf-part="account-signin">
   {!joining&&<div data-rf-part="account-brand">
    <Icon name="reeflat-logo" defaultOnly/>
    <h3>{title}</h3>
    <p data-rf-part="sync-signin-required" role="status">{translate(zh, "sync.signInToUseSync")}</p>
   </div>}
   {managed&&!status&&<p role="status">{translate(zh,methodsFailed?'account.unknown':'account.checking')} {methodsFailed&&<button type="button" onClick={()=>refreshMethods(v=>v+1)}>{translate(zh,'sync.retry')}</button>}</p>}
   {tabMode&&managed&&<div data-rf-part="account-tabs" role="group" aria-label={translate(zh, "sync.signInMethod")}>
    {rows.filter(row=>offered(row.signIn)).map(row=><button key={row.channel} type="button" data-rf-variant="text" aria-pressed={channel===row.channel}
     disabled={inactive} onClick={()=>{if(channel!==row.channel)choose(row.signIn);}}>
      <Icon name={row.icon}/>
      <span>{row.title}</span>
    </button>)}
   </div>}
   {!tabMode&&<div data-rf-part="settings-actions">
    {joining&&<strong>{title}</strong>}
    <button type="button" data-rf-variant="text" disabled={inactive} onClick={()=>choose(defaultMode)}>
     <Icon name="reeflat-chevron-left"/>
     {translate(zh, "sync.backToSignIn")}
    </button>
   </div>}
   {(!managed||status)&&verification}
   {tabMode&&managed&&status&&channel==='email'&&<div data-rf-part="account-alternatives">
    {offered(mode==='email'?'email-login':'email')&&<button type="button" data-rf-variant="text" disabled={inactive}
     onClick={()=>choose(mode==='email'?'email-login':'email')}>{mode==='email'?(translate(zh, "sync.useAVerificationCode")):(translate(zh, "sync.useAPassword"))}</button>}
    {offered('register')&&<button type="button" data-rf-variant="text" disabled={inactive} onClick={()=>choose('register')}>{register}</button>}
   </div>}
   {(mode==='phone'||mode==='wechat')&&<p data-rf-ui="help">{translate(zh, "sync.firstVerificationCreatesAnAccountSignInFirst")}</p>}
  </div></SettingsGroup>
   <SettingsGroup title={translate(zh,'account.membership')}>{signedOut}</SettingsGroup>
   <SettingsGroup title={translate(zh,'account.devices')}>{signedOut}</SettingsGroup>
   <SettingsGroup title={translate(zh,'account.redemption')}>{signedOut}</SettingsGroup>
  </>}
 </div>;
}
