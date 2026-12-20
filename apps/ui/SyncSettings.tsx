import {View,signal,type ViewRef} from "nsh";
import {layers} from "./LayerHost";
import {Button,confirmAction} from "./ShellControls";
import {allocate,invoke} from "./workbench";
import {Group,Pill,Warning,Row,Toggle,Field,Label,Segments,message,dialog,closeDialog,draft,guarded,type Page,type SettingsScope} from "./SettingsControls";
import type {AccountState} from "./AccountSettings";
import {appearanceTokens as theme} from "./native-appearance";
import {secureAddress} from "./ServiceSettings";
import {TextMergeReview} from "./markdown/MergeReview";

const metrics=["received","materialized","pendingMaterialization","conflicts","validationFailed","pendingSend","pendingReceive"];
type Member={id:string;displayName:string;current:boolean;platform:string;status:string;generation?:string;available?:boolean};
type Plan={planId:string;drafts:number;pending:number;unknown:number;conflicts:number;address?:string;serverKey?:string;occupied?:boolean};
type Hub={role:string;state:string;paused:boolean;hostEnabled:boolean;canToggle:boolean;canEnable:boolean;canJoinEmptySpace:boolean;location?:{address:string;remoteAddress?:string};serverKey?:string;address?:string};
type Location={endpoint:string;region:string;bucket:string;prefix:string;virtualHosted:boolean};
type Relay={mode?:string;location?:Location;paused:boolean;phase?:string;administrator:boolean;acceleration:boolean;code?:string};
type Maintenance={role:string;stage:string;decisionId?:string;canManage:boolean;pending:number;unknown:number;conflicts:number;drafts:number;members?:{deviceId:string;platform:string;state:string;displayName?:string;status?:string}[];imports?:{id:string;count:number}[]};
type Version={transactionId:string;local:boolean;deleted:boolean};
type Conflict={fileId:string;fingerprint:string;name:string;versions:Version[]};
type Chunk={fileId:string;contentBase64:string;offset:number;nextOffset:number|null;size:number};
function client(scope:SettingsScope){
 return <T,>(action:string,fields:object={})=>invoke<T>("platform.sync."+action,{context:scope.current().context,...fields});
}
const bytes64=(bytes:Uint8Array)=>{
 let result="";
 for(let offset=0;offset<bytes.length;offset+=8192)result+=String.fromCharCode(...bytes.subarray(offset,offset+8192));
 return btoa(result);
};
async function maintenance(scope:SettingsScope){
 const call=client(scope),t=message(scope),read=()=>call<Maintenance>("maintenance.read");
 const status=signal(await read());
 const heading=()=>t("sync.maintenance"+({pending:"Pending",sealed:"Sealed",active:"Active",retired:"Retired"}[status().stage]??"Local"));
 const blocked=(label:string)=><Button disabled label={label} press={()=>{}}/>;
 dialog("maintenance",t("sync.maintenance"),560,()=> <>
  <View class="flex-row justify-between items-center"><Label bold text={heading()}/><Button variant="text" label={t("workbench.refresh")} press={async()=>status.set(await read())}/></View>
  {(["pending","unknown","conflicts","drafts"] as const).map(key=><View class="flex-row items-center justify-between" style={{minHeight:30,borderBottomWidth:1,borderColor:theme()["border-soft"]}}><Label text={t("sync.mode"+key[0].toUpperCase()+key.slice(1))}/><Label text={String(status()[key])}/></View>)}
  {status().members?.map(member=><Row inset title={member.displayName||member.platform||member.deviceId} detail={member.state||member.status}>
   {status().canManage&&member.state==="waiting"&&status().stage==="sealed"&&blocked(t("sync.retire"))}
  </Row>)}
  {status().imports?.map(item=><Label small text={item.id+" · "+item.count}/>)}
  {status().role!=="none"&&<Warning text={scope.locale()==="zh"?"当前服务暂不支持签名差异包和设备退役。":"Signed difference archives and device retirement are unavailable."}/>}
  <View class="flex-row flex-wrap justify-end" style={{gap:8}}>
   {status().canManage&&status().stage==="pending"&&blocked(t("sync.seal"))}
   {status().canManage&&status().stage==="sealed"&&blocked(t("sync.activate"))}
   {status().role==="client"&&blocked(t("sync.exportDifference"))}
   {status().canManage&&blocked(t("sync.importDifference"))}
  </View>
 </>);
}
export async function readConflictText(fileId:string,readChunk:(offset:number)=>Promise<Chunk>){
  let offset=0;
  const bytes:number[]=[];
  for(;;){
   const chunk=await readChunk(offset);
   const body=atob(chunk.contentBase64);
   if(chunk.fileId!==fileId||chunk.offset!==offset||chunk.size>4*1024*1024||body.length>65536||offset+body.length>chunk.size)throw Error("invalid_version_chunk");
   for(let i=0;i<body.length;i++)bytes.push(body.charCodeAt(i));
   offset+=body.length;
   if(chunk.nextOffset===null&&offset===chunk.size)return new TextDecoder("utf-8",{fatal:true}).decode(new Uint8Array(bytes));
   if(chunk.nextOffset!==offset||!body.length)throw Error("invalid_version_size");
  }
}
async function compare(scope:SettingsScope,item:Conflict,candidate:Version,after:()=>Promise<void>){
 const call=client(scope),t=message(scope);
 const read=(transactionId?:string)=>readConflictText(item.fileId,offset=>call<Chunk>("conflicts.version",{fingerprint:item.fingerprint,transactionId,offset}));
 const own=item.versions.find(version=>version.local);
 if(!own)throw Error("conflict");
 const [base,local,remote]=await Promise.all([read().catch(reason=>{if(reason.message==="not_found")return "";throw reason;}),own.deleted?"":read(own.transactionId),candidate.deleted?"":read(candidate.transactionId)]);
 const receipt={requestId:await allocate(),fileId:item.fileId,conflictFingerprint:item.fingerprint,transactionId:candidate.transactionId};
 const unknown=signal(false),busy=signal(false);
 async function apply(body?:string,transactionId=candidate.transactionId){
  if(busy()||unknown())return;
  receipt.transactionId=transactionId;
  await resolve(body);
 }
 async function resolve(body?:string){
  if(busy())return;
  busy.set(true);
  try{
   const result=await call<{requestId:string;status:string;published:boolean}>(unknown()?"conflicts.outcome":"conflicts.resolve",{...receipt,...(body===undefined?{}:{sourceBase64:bytes64(new TextEncoder().encode(body))})});
   if(result.requestId!==receipt.requestId||result.status!=="confirmed"||!result.published)throw Error("unknown");
   await closeDialog();await after();
  }catch{unknown.set(true);throw Error(t("sync.recoveryIsUnconfirmedCheckTheOriginalRequest"));}
  finally{busy.set(false);}
 }
 dialog("merge-review",item.name,740,()=> <><TextMergeReview sides={{local:t("sync.currentVersion"),remote:t("sync.incomingVersion")}} locale={scope.locale()} base={base} local={local} remote={remote} onApply={apply} canApply={!unknown()&&!busy()}>
   <View class="flex-row flex-wrap" style={{gap:16}}>
    <Button variant="text" label={t("sync.keepCurrentVersion")} disabled={busy()||unknown()} press={()=>apply(undefined,own.transactionId)}/>
    <Button variant="text" label={t("sync.keepOtherVersion")} disabled={busy()||unknown()||candidate.deleted} press={()=>apply()}/>
   </View>
  </TextMergeReview>
 {unknown()&&<Button label={t("settings.checkState")} disabled={busy()} press={()=>resolve()}/>}</>);
}
function SyncMode(props:{scope:SettingsScope;eligible:boolean}){
 const scope=props.scope;
 const t=message(scope),zh=()=>scope.locale()==="zh",call=client(scope);
 const read=()=>call<Relay>("relay.read");
 const relay=guarded<Relay>(scope,"relay",read,{paused:false,administrator:false,acceleration:false});
 const hub=guarded<Hub>(scope,"hub",()=>call("connection.read"),{role:"local",state:"",paused:false,hostEnabled:false,canToggle:false,canEnable:false,canJoinEmptySpace:false});
 const selected=signal(""),mode=()=>relay.value().mode||"none",target=()=>selected()||mode();
 const fields=signal<Record<string,string>>({}),problem=signal(""),refs=new Map<string,ViewRef>(),advanced=signal(false),virtual=signal<boolean|null>(null);
 const location=()=>relay.value().location;
 const value=(key:string)=>fields()[key]??String(location()?.[key as keyof Location]??(key==="region"?"us-east-1":""));
 const dirty=()=>Object.keys(fields()).length>0||virtual()!==null;
 draft(scope,"sync",dirty);
 const clear=()=>{fields.set({});problem.set("");virtual.set(null);selected.set("");};
 const invalid=(key:string)=>{problem.set(key);refs.get(key)?.focus();};
 const field=(key:string,label:string,secret=false,limit=512)=><Row title={label}>
  <Field stretch secret={secret} limit={limit} label={label} value={value(key)} set={next=>{fields.set({...fields(),[key]:next});problem.set("");}} bind={node=>refs.set(key,node)}
   error={problem()===key?(key==="serverKey"?(zh()?"请输入 64 位十六进制指纹":"Enter 64 hex digits"):key==="address"||key==="endpoint"?(zh()?"请输入 HTTPS 地址":"Enter an HTTPS address"):t("sync.relayInvalidConfiguration")):""}/>
 </Row>;
 const request=(action:string,params:object={})=>{
  const state=action.startsWith("relay.")?relay:hub;
  return state.write(async()=>{
   const result=await call<Plan>(action,params);
   if(action==="connection.write"&&result.planId){await review(true,result);return;}
   if(["connection.write","relay.configure","relay.join","relay.initialize"].includes(action))clear();
   if(action==="authority.enable"||action==="connection.write")await relay.refresh();
  });
 };
 async function members(s3:boolean,available=false){
  const list=async():Promise<Member[]>=>{
   if(!s3)return call<Member[]>(available?"devices.list":"devices.members");
   const records=await call<{deviceId:string;revoked:boolean}[]>("relay.members");
   return records.map(item=>({id:item.deviceId,displayName:item.deviceId,current:false,platform:"",status:item.revoked?"revoked":"approved"}));
  };
  const items=signal(await list());
  const memberChange=async(row:Member,approve:boolean)=>{
   await call(s3?"relay.revoke":approve?"devices.approve":"devices.revoke",{deviceId:row.id,...(approve?{generation:row.generation}:{})});
   items.set(await list());
  };
  dialog("sync-members",available?t("sync.chooseHubDevice"):(zh()?"同步成员":"Members"),560,()=> <>
   {items().map(row=><Row inset title={row.displayName||row.id} detail={row.platform||row.status}>
    {available?<Button label={t("sync.bindDataHub")} disabled={!row.available} press={async()=>{await request("connection.write",{deviceId:row.id});if(!hub.disabled()&&layers.top()?.key==="sync-members")await closeDialog();}}/>:
     !row.current&&(!s3||relay.value().administrator)&&<Button label={row.status==="revoked"?(zh()?"重新批准":"Approve"):t("sync.revokeMember")} disabled={s3&&row.status==="revoked"} press={()=>{
      const approve=row.status==="revoked";
      confirmAction(scope.locale(),(row.displayName||row.id)+" · "+(approve?(zh()?"允许此设备重新同步？":"Allow this device to sync again?"):(zh()?"撤销后，该设备将无法继续同步。":"This device will lose sync access.")),approve?(zh()?"重新批准":"Approve"):t("sync.revokeMember"),()=>memberChange(row,approve));
     }}/>}
   </Row>)}
  </>);
 }
 function manual(){
  if(!secureAddress(value("address")))return invalid("address");
  if(!/^[a-f\d]{64}$/i.test(value("serverKey")))return invalid("serverKey");
  return request("connection.write",{address:value("address"),serverKey:value("serverKey").toLowerCase()});
 }
 function storage(){
  const endpoint=value("endpoint").trim(),region=value("region").trim(),bucket=value("bucket").trim(),prefix=value("prefix").trim();
  if(!secureAddress(endpoint))return invalid("endpoint");
  if(!region)return invalid("region");
  if(!bucket||bucket.length>63||/[\s/]/.test(bucket))return invalid("bucket");
  if(!prefix)return invalid("prefix");
  const accessKeyId=value("accessKeyId"),secretAccessKey=value("secretAccessKey"),sessionToken=value("sessionToken");
  const previous=location();
  const changed=!previous||previous.endpoint!==endpoint||previous.bucket!==bucket||previous.region!==region||previous.prefix!==prefix||previous.virtualHosted!==(virtual()??previous.virtualHosted)||!!(accessKeyId||secretAccessKey||sessionToken);
  if(changed&&!accessKeyId)return invalid("accessKeyId");
  if(changed&&!secretAccessKey)return invalid("secretAccessKey");
  return {location:{endpoint,region,bucket,prefix,virtualHosted:virtual()??location()?.virtualHosted??false},credentials:changed?{accessKeyId,secretAccessKey,sessionToken}:undefined};
 }
 function relayChange(action:string){
  const config=storage();if(!config)return;
  if(action==="join"&&(!value("code")||!!value("password")===!!value("recovery")))return invalid(!value("code")?"code":"password");
  return request("relay."+action,{...config,password:value("password"),code:value("code"),recovery:value("recovery"),mode:"s3"});
 }
 async function review(rebind=false,binding?:Plan){
  const config=target()==="s3"&&!rebind?storage():{};
  if(!config)return;
  const plan=rebind?{...await call<Plan>("relay.mode-review"),...(binding??await call<Plan>("connection.rebind.preflight",{address:value("address"),serverKey:value("serverKey")}))}:await call<Plan>("relay.mode-preflight",{mode:target(),...config,password:value("password")});
  if(!plan)throw Error("stale_plan");
  const seal=signal(false),working=signal(false);
  dialog("sync-review",t("sync.modePreflight"),520,()=> <>
   <Label text={[plan.address,plan.serverKey].filter(Boolean).join(" · ")}/>
   {(["drafts","pending","unknown","conflicts"] as const).map(key=><Row inset title={t("sync.mode"+key[0].toUpperCase()+key.slice(1))}><Label text={String(plan[key])}/></Row>)}
   {!!plan.pending&&<Toggle title={t("sync.modeSealPending")} checked={seal()} change={seal.set}/>}
   <Button variant="primary" disabled={working()||!plan.planId||!!plan.occupied||!!plan.pending&&!seal()} label={zh()?"确认切换":"Apply switch"} press={async()=>{
    working.set(true);
    try{await call(rebind?"connection.rebind":"relay.mode-apply",{planId:plan.planId,sealPending:seal()});clear();await Promise.all([relay.refresh(),hub.refresh()]);working.set(false);await closeDialog();}
    finally{working.set(false);}
   }}/>
  </>,()=>!working());
 }
 const secret=async(action:string,label:string)=>{
  const value=await call<string>("relay."+action);
  dialog(action,label,480,()=> <Label text={value}/>);
 };

 const modes=["none","hub","s3"];
 return <Group title={t("sync.settingsTitle")}>
  <Row first title={t("sync.modeLabel")}><Segments options={[t("sync.modeDisabled"),t("sync.dataHub"),t("sync.relayTitle")]} selected={modes.indexOf(target())} change={index=>selected.set(modes[index])}/></Row>
  {target()==="none"&&<Row title={t("sync.syncStatus")}><Pill text={t("sync.modeLocalOnly")}/></Row>}
  {target()==="hub"&&<>
   <Row title={t("sync.syncStatus")} detail={hub.value().location?.address??hub.value().address}><Label text={hub.value().role}/></Row>
   {!!hub.value().serverKey&&<Row title={t("sync.hubFingerprint")} detail={hub.value().serverKey}/>}
   {hub.value().canToggle&&<Toggle disabled={hub.disabled()||!props.eligible} title={t("sync.hostOnThisDevice")} checked={hub.value().hostEnabled} change={enabled=>request("authority.enable",{enabled})}/>}
   {hub.value().canEnable&&!hub.value().canToggle&&<Button label={t("sync.enableDataHub")} disabled={!props.eligible} press={()=>request("authority.enable")}/>}
   {hub.value().canJoinEmptySpace&&<Button label={t("sync.joinEmptySpace")} disabled={!props.eligible} press={()=>request("connection.join")}/>}
   <Toggle title={zh()?"暂停同步":"Pause sync"} checked={hub.value().paused} disabled={hub.disabled()} change={paused=>request("connection.pause",{paused})}/>
   <Row><Button label={t("settings.syncNow")} disabled={!props.eligible||hub.disabled()||hub.value().paused} press={()=>request("connection.check")}/>
    <Button label={zh()?"同步成员":"Members"} press={()=>members(false)}/>
    <Button label={t("sync.chooseHubDevice")} disabled={!props.eligible} press={()=>members(false,true)}/>
   </Row>
   {field("address",t("sync.hubAddress"))}{field("serverKey",t("sync.hubFingerprint"),false,64)}
   <Row><Button label={t("sync.bindDataHub")} disabled={!props.eligible||hub.disabled()} press={manual}/>
    {hub.value().role==="client"&&<Button label={zh()?"重新绑定":"Rebind"} press={()=>review(true)}/>}
   </Row>
   {hub.feedback()}
  </>}
  {target()==="s3"&&<>
   {field("endpoint",t("sync.relayEndpoint"))}{field("region",t("sync.relayRegion"),false,64)}{field("bucket",t("sync.relayBucket"),false,63)}{field("prefix",t("sync.relayPrefix"),false,768)}
   {field("accessKeyId","Access Key ID",false,128)}{field("secretAccessKey","Secret Access Key",true,256)}
   <Button variant="text" label={t("sync.relayAdvanced")} trailingIcon={advanced()?"reeflat-chevron-up":"reeflat-chevron-down"} press={()=>advanced.set(!advanced())}/>
   {advanced()&&<>
    {field("sessionToken",t("sync.relaySessionToken"),true,8192)}
    <Toggle title={t("sync.relayVirtualHosted")} checked={virtual()??!!location()?.virtualHosted} change={virtual.set}/>
   </>}
   <Row><Button label={t("sync.relayTest")} disabled={relay.disabled()} press={()=>relayChange("test")}/>
   <Button label={zh()?"保存配置":"Save configuration"} disabled={relay.disabled()} press={()=>relayChange("configure")}/></Row>
   {relay.value().phase!=="ready"&&<>
    {field("password",t("sync.relayPassword"),true,1024)}
    {field("recovery",t("sync.relayRecoveryKey"),true,128)}
    {field("code",t("sync.relayInvitation"),true,8192)}
    <Row><Button label={t("sync.relayDeviceCode")} press={()=>secret("device-code",t("sync.relayDeviceCode"))}/>
     {relay.value().phase!=="ready"&&<Button label={zh()?"初始化":"Initialize"} disabled={!props.eligible||relay.disabled()} press={()=>relayChange("initialize")}/>}
     <Button label={t("sync.relayJoin")} disabled={!props.eligible||relay.disabled()} press={()=>relayChange("join")}/>
    </Row>
   </>}
   {relay.value().phase==="ready"&&<>
    <Toggle title={zh()?"暂停同步":"Pause sync"} checked={relay.value().paused} change={paused=>request("relay.pause",{paused})}/>
    <Row><Button label={t("settings.syncNow")} disabled={!props.eligible||relay.value().paused} press={()=>request("relay.check")}/>
     <Button label={zh()?"同步成员":"Members"} press={()=>members(true)}/>
     {relay.value().administrator&&<Button label={t("sync.relayShowRecovery")} press={()=>secret("recovery",t("sync.relayRecoveryKey"))}/>}
    </Row>
    {relay.value().administrator&&<>
     {field("code",t("sync.relayDeviceCode"),true,8192)}
     <Button label={zh()?"批准设备":"Approve device"} disabled={!value("code")||relay.disabled()} press={()=>relay.write(async()=>{
      const invitation=await call<string>("relay.approve",{code:value("code")});
      fields.set({...fields(),code:""});
      dialog("invitation",t("sync.relayInvitation"),480,()=> <Label text={invitation}/>);
     })}/>
    </>}
   </>}
  </>}
  {target()!=="none"&&<Toggle title={t("sync.lanAcceleration")} checked={relay.value().acceleration} disabled={relay.disabled()} change={enabled=>request("relay.acceleration",{enabled})}/>}
  {target()!==mode()&&target()!=="s3"&&<Row><Button variant="primary" label={t("sync.modePreflight")} disabled={relay.disabled()||!props.eligible&&target()!=="none"} press={()=>review()}/></Row>}
  {relay.feedback()}
 </Group>;
}
export function Synchronization(props:Page){
 const scope=props.scope;
 const t=message(scope),call=client(scope);
 const overview=guarded<Record<string,number>>(scope,"status",()=>call("status.read"),{});
 const account=guarded<AccountState>(scope,"sync-account",()=>invoke("platform.account.status",{context:scope.current().context}),{signedIn:false,supported:false,entitlements:[]});
 const conflicts=guarded<{items:Conflict[]}>(scope,"conflicts",()=>call("conflicts.list"),{items:[]});
 return <>
  <Group title={t("sync.overview")}>
   <Row first bold title="Sync v1"><Button variant="text" label={t("sync.maintenance")} press={()=>maintenance(scope)}/></Row>
   <View class="flex-row flex-wrap" style={{gap:8,paddingHorizontal:20,paddingVertical:12}}>
   {metrics.map(key=><View style={{width:"15%",minWidth:88,gap:4}}>
    <Label small text={t("sync."+key)}/><Label bold text={String(overview.value()[key]??"…")}/>
   </View>)}</View>{overview.feedback()}
  </Group>
  <Group title={t("sync.reeflatAccount")}>
   <Row first title={t(account.value().signedIn?"account.signedIn":"account.signedOut")}><Button variant="text" label={t("account.accountLink")} trailingIcon="reeflat-chevron-right" press={()=>scope.select("account")}/></Row>{account.feedback()}
  </Group>
  <SyncMode scope={scope} eligible={account.value().signedIn&&account.value().entitlements.includes("selfHostedMultiDevice")}/>
  <Group title={t("sync.syncConflicts")}>
   {!conflicts.disabled()&&!conflicts.value().items.length&&<Row first title={t("sync.noConflicts")}/>}
   {conflicts.value().items.map(item=><Row first title={item.name}>{item.versions.filter(version=>!version.local).map(version=><Button variant="text" label={scope.locale()==="zh"?"查看版本":"Review versions"} press={()=>compare(scope,item,version,conflicts.refresh)}/>)}</Row>)}
   {conflicts.feedback()}
  </Group>
 </>;
}
