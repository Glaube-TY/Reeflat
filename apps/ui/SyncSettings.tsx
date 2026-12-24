import {View,Scroll,windowSize,Picker,signal,type ViewRef} from "nsh";
import {layers,presentLayer} from "./LayerHost";
import {shellTitlebar,Button,confirmAction} from "./ShellControls";
import {allocate,invoke} from "./workbench";
import {Group,native,Pill,Warning,Row,Toggle,Field,Label,Segments,message,dialog,closeDialog,draft,guarded,type Page,type SettingsScope} from "./SettingsControls";
import type {AccountState} from "./AccountSettings";
import {appearanceTokens as theme} from "./native-appearance";
import {secureAddress} from "./ServiceSettings";
import {TextMergeReview} from "./markdown/MergeReview";

const metrics=["received","materialized","pendingMaterialization","conflicts","validationFailed","pendingSend","pendingReceive"];
type Member={id:string;displayName:string;current:boolean;platform:string;status:string;generation?:string;available?:boolean};
type Plan={planId:string;drafts:number;pending:number;unknown:number;conflicts:number;address?:string;serverKey?:string;occupied?:boolean};
type Hub={role:string;state:string;paused:boolean;hostEnabled:boolean;canToggle:boolean;canEnable:boolean;canJoinEmptySpace:boolean;spaceJoinPending?:boolean;location?:{address:string;remoteAddress?:string};serverKey?:string;address?:string};
type Location={endpoint:string;region:string;bucket:string;prefix:string;virtualHosted:boolean};
type Relay={mode?:string;location?:Location;paused:boolean;phase?:string;administrator:boolean;acceleration:boolean;code?:string};
type Maintenance={role:string;stage:string;sealSeq?:string;sealHash?:string;decisionId?:string;canManage:boolean;pending:number;unknown:number;conflicts:number;drafts:number;members?:{deviceId:string;platform:string;state:string;displayName?:string;status?:string}[];imports?:{id:string;deviceId:string;count:number}[]};
type Version={content?:object;transactionId:string;local:boolean;deleted:boolean};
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
type Difference={id:string;size:number;path:string};
type Upload={id:string;size:number;name:string};
type Action="retire"|"activate"|"seal"|"import";
const limit=256*1024*1024;
async function maintenance(scope:SettingsScope){
 const call=client(scope),t=message(scope),read=()=>call<Maintenance>("maintenance.read");
 const status=signal<Maintenance>({role:"none",stage:"",pending:0,unknown:0,conflicts:0,drafts:0,canManage:false});
 const busy=signal(false),error=signal(""),progress=signal<number|undefined>(undefined),archive=signal<Difference|undefined>(undefined);
 const heading=()=>t(status().role==="none"?"sync.maintenanceLocal":"sync.maintenance"+({pending:"Pending",sealed:"Sealed",active:"Active",retired:"Retired"}[status().stage]??"Local"));
 const run=async(mode:"read"|"upload"|"save"|"change",work:()=>Promise<void>)=>{
  if(busy())return;
  busy.set(true);error.set("");
  try{await work();}
  catch(reason){
   const code=reason instanceof Error?reason.message:String(reason);
   const key=mode==="save"?"saveDifferenceFailed":mode==="read"?"maintenanceUnavailable":code==="forbidden"?"maintenanceApproval":code==="sync_switch_unsettled"?"modeResolveFirst":code==="conflict"?"maintenanceChanged":mode==="upload"||["invalid_argument","incompatible_root","body_too_large","relay_object_integrity"].includes(code)?"invalidDifference":"maintenanceUnknown";
   error.set(t("sync."+key));
   try{status.set(await read());}catch{status.set({...status(),stage:"",role:"none",canManage:false});}
  }finally{busy.set(false);progress.set(undefined);}
 };
 const refresh=()=>run("read",async()=>status.set(await read()));
 const confirm=(action:Action,deviceId?:string,upload?:Upload)=>{
  const decisionId=action==="seal"?undefined:status().decisionId;
  const question=t("sync.confirm"+action[0].toUpperCase()+action.slice(1),deviceId??"");
  const review=upload?[upload.name,upload.size+" B",upload.id,question].join("\n"):question;
  confirmAction(scope.locale(),review,t(action==="import"?"sync.importDifference":"sync."+action),()=>run("change",async()=>{
   status.set(await call<Maintenance>("maintenance.change",{action,decisionId,deviceId,id:upload?.id}));
  }));
 };
 const transfer=async<T,>(operation:string,input:object={})=>{
  progress.set(0);
  let live=true;
  const timer=setInterval(()=>void native<number|null>("difference.progress").then(value=>{if(live&&value!==null)progress.set(value);}).catch(()=>{}),120);
  try{return await native<T>(operation,input);}finally{live=false;clearInterval(timer);}
 };
 const upload=()=>run("upload",async()=>{
  let selected:Upload|false;
  if(scope.seed.desktop||scope.seed.android)selected=await transfer<Upload|false>("difference.upload");
  else{
   const [picked]=await Picker.pickFiles({filters:[{name:"ZIP",extensions:["zip"]}],maxSize:limit});
   if(!picked)return;
   if(!picked.file||!picked.name.toLowerCase().endsWith(".zip")||!picked.size||picked.size>limit)throw Error("invalid_argument");
   const bytes=new Uint8Array(await picked.file.arrayBuffer());
   if(bytes.length!==picked.size)throw Error("invalid_argument");
   let id:string|undefined;
   for(let offset=0;offset<bytes.length;offset+=8192){
    const chunk=bytes.subarray(offset,offset+8192);
    const result:{id:string;offset:number}=await call("maintenance.change",{action:"upload",id,offset,chunk:bytes64(chunk)});
    if(!result.id||id&&id!==result.id||result.offset!==offset+chunk.length)throw Error("invalid_argument");
    id=result.id;
    progress.set(Math.floor(result.offset*100/bytes.length));
   }
   if(!id)throw Error("invalid_argument");
   selected={id,name:picked.name,size:bytes.length};
  }
  if(selected)confirm("import",undefined,selected);
 });
 const save=()=>run("save",async()=>{
  const item=archive();
  if(!item||!item.size||item.size>limit)throw Error("invalid_argument");
  if(scope.seed.desktop||scope.seed.android){await transfer("application.save",{kind:"difference",id:item.id});return;}
  const parts:Uint8Array<ArrayBuffer>[]=[];
  for(let offset=0;offset<item.size;){
   const result=await call<{chunk:string;size:number}>("maintenance.read",{id:item.id,offset});
   const raw=atob(result.chunk);
   if(result.size!==item.size||!raw.length||raw.length>8192||offset+raw.length>item.size)throw Error("invalid_argument");
   parts.push(Uint8Array.from(raw,c=>c.charCodeAt(0)));
   offset+=raw.length;
   progress.set(Math.floor(offset*100/item.size));
  }
  const link=(globalThis as typeof globalThis&{document:{createElement(tag:"a"):{href:string;download:string;click:()=>void}}}).document.createElement("a");
  link.href=URL.createObjectURL(new Blob(parts,{type:"application/zip"}));
  link.download=item.id+".zip";
  link.click();
  setTimeout(()=>URL.revokeObjectURL(link.href),30000);
 });
 const admin=()=>status().role==="hub"&&status().canManage;
 const blocked=()=>!!(status().members?.some(member=>member.state==="waiting")||status().pending||status().unknown||status().conflicts);
 await refresh();
 presentLayer({key:"maintenance",kind:"modal",placement:"center",titlebar:shellTitlebar(),beforeClose:()=>!busy(),content:()=> <View role="dialog" accessibilityLabel={t("sync.maintenance")} style={{width:Math.min(560,windowSize().width-48),maxHeight:windowSize().height-120,paddingHorizontal:20,paddingVertical:16,borderRadius:10,borderWidth:1,borderColor:theme()["border-soft"],backgroundColor:theme()["dialog-bg"]}}>
  <Scroll style={{flexShrink:1}}><View style={{gap:16,width:Math.min(518,windowSize().width-90)}}>
  <View style={{alignItems:"flex-start",paddingVertical:8,gap:8,borderBottomWidth:1,borderColor:theme()["border-soft"]}}>
   <Label bold text={status().stage?heading():""}/>
   <Button variant="text" height={24} fontSize={12} color={theme()["text-secondary"]} disabled={busy()} label={t("sync.refresh")} press={refresh}/>
  </View>
  {status().role!=="none"&&<>
   <View>
    {status().sealHash&&<View class="flex-row items-start" style={{gap:12,paddingVertical:8,borderBottomWidth:1,borderColor:theme()["border-soft"]}}>
     <View style={{width:44}}><Label text={t("sync.sealPoint")}/></View>
     <View style={{flex:1}}><Label text={status().sealSeq+" · "+status().sealHash}/></View>
    </View>}
   {(["pending","unknown","conflicts","drafts"] as const).map(key=><View class="flex-row items-center justify-between" style={{minHeight:37,borderBottomWidth:1,borderColor:theme()["border-soft"]}}><Label text={t(key==="conflicts"?"sync.conflicts":"sync.mode"+key[0].toUpperCase()+key.slice(1))}/><Label text={String(status()[key])}/></View>)}
   </View>
   {status().members?.map(member=><View class="flex-row items-center justify-between">
    <View style={{flex:1}}><Label text={member.platform+" · "+t("sync."+member.state)}/><Label small text={member.deviceId}/></View>
    {admin()&&member.state==="waiting"&&status().stage==="sealed"&&<Button variant="ghost" color={theme().danger} fontSize={13} disabled={busy()} label={t("sync.retire")} press={()=>confirm("retire",member.deviceId)}/>}
   </View>)}
   {status().role==="hub"&&!admin()&&<Label text={t("sync.maintenanceApproval")+" "+t("sync.maintenanceReview")}/>}
   {admin()&&status().stage==="sealed"&&blocked()&&<Label text={t("sync.maintenanceBlocked")}/>}
   <View class="flex-row flex-wrap justify-end" style={{gap:8}}>
    {admin()&&status().stage==="pending"&&<Button height={30} fontSize={13} disabled={busy()} label={t("sync.seal")} press={()=>confirm("seal")}/>}
    {admin()&&status().stage==="sealed"&&<Button height={30} fontSize={13} disabled={busy()||blocked()} label={t("sync.activate")} press={()=>confirm("activate")}/>}
    {admin()&&status().stage==="active"&&<Button height={30} fontSize={13} disabled={busy()} label={t("sync.importDifference")} press={upload}/>}
    {status().role==="client"&&<Button height={30} fontSize={13} disabled={busy()} label={t("sync.exportDifference")} press={()=>run("change",async()=>archive.set(await call<Difference>("maintenance.change",{action:"export"})))}/>}
    {status().role==="client"&&archive()&&<Button height={30} fontSize={13} disabled={busy()} label={t("sync.saveDifference")} press={save}/>}
   </View>
   {archive()&&status().role==="client"&&<Label small text={t("sync.exportReady")+" "+archive()?.path}/>}
   {status().imports?.map(item=><View><Label bold text={t("sync.reviewImport",item.count)}/><Label text={item.deviceId+" · "+item.id}/></View>)}
  </>}
  {progress()!==undefined&&<Label text={t("sync.differenceProgress",progress()??0)}/>}
  {!!error()&&<Warning text={error()}/>}
  </View></Scroll>
 </View>});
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
 const [base,local,remote]=own.content&&candidate.content?["",JSON.stringify(own.content,null,2),JSON.stringify(candidate.content,null,2)]:await Promise.all([read().catch(reason=>{if(reason.message==="not_found")return "";throw reason;}),own.deleted?"":read(own.transactionId),candidate.deleted?"":read(candidate.transactionId)]);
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
   type Outcome={requestId:string;status:string;published:boolean};
   let result=await call<Outcome>(unknown()?"conflicts.outcome":"conflicts.resolve",{...receipt,...(body===undefined?{}:{sourceBase64:bytes64(new TextEncoder().encode(body))})});
   for(const delay of [150,350,700,1200,1800]){
    if(result.requestId!==receipt.requestId||result.status!=="unknown")break;
    await new Promise(done=>setTimeout(done,delay));
    result=await call<Outcome>("conflicts.outcome",receipt);
   }
   if(result.requestId!==receipt.requestId||result.status!=="confirmed"||!result.published)throw Error("unknown");
   await closeDialog();await after();
  }catch{unknown.set(true);throw Error(t("sync.recoveryIsUnconfirmedCheckTheOriginalRequest"));}
  finally{busy.set(false);}
 }
 dialog(scope,"merge-review",item.name,740,()=> <><TextMergeReview sides={{local:t("sync.currentVersion"),remote:t("sync.incomingVersion")}} locale={scope.locale()} base={base} local={local} remote={remote} onApply={apply} canApply={!own.content&&!unknown()&&!busy()}>
   <View class="flex-row flex-wrap" style={{gap:16}}>
    <Button variant="text" label={t("sync.keepCurrentVersion")} disabled={busy()||unknown()} press={()=>apply(undefined,own.transactionId)}/>
    <Button variant="text" label={t("sync.keepOtherVersion")} disabled={busy()||unknown()||candidate.deleted&&!candidate.content} press={()=>apply()}/>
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
  <Field stretch autoCorrect={false} secret={secret} limit={limit} label={label} value={value(key)} set={next=>{fields.set({...fields(),[key]:next});problem.set("");}} bind={node=>refs.set(key,node)}
   error={problem()===key?(key==="serverKey"?(zh()?"请输入 64 位十六进制指纹":"Enter 64 hex digits"):key==="address"?t("sync.checkHubAddressAndFingerprint"):key==="endpoint"?(zh()?"请输入 HTTPS 地址":"Enter an HTTPS address"):t("sync.relayInvalidConfiguration")):""}/>
 </Row>;
 const request=(action:string,params:object={})=>{
  const state=action.startsWith("relay.")?relay:hub;
  return state.write(async()=>{
   const result=await call<Plan>(action,params);
   if(action==="connection.write"&&result.planId){await review(true,result);return;}
   if(["connection.write","connection.join","relay.configure","relay.join","relay.initialize"].includes(action))clear();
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
  dialog(scope,"sync-members",available?t("sync.chooseHubDevice"):(zh()?"同步成员":"Members"),560,()=> <>
   {items().map(row=><Row inset title={row.displayName||row.id} detail={row.platform||row.status}>
    {available?<Button label={t("sync.bindDataHub")} disabled={!row.available} press={async()=>{await request("connection.write",{deviceId:row.id});if(!hub.disabled()&&layers.top()?.key==="sync-members")await closeDialog();}}/>:
     !row.current&&(!s3||relay.value().administrator)&&<Button label={row.status==="revoked"?(zh()?"重新批准":"Approve"):t("sync.revokeMember")} disabled={s3&&row.status==="revoked"} press={()=>{
      const approve=row.status==="revoked";
      confirmAction(scope.locale(),(row.displayName||row.id)+" · "+(approve?(zh()?"允许此设备重新同步？":"Allow this device to sync again?"):(zh()?"撤销后，该设备将无法继续同步。":"This device will lose sync access.")),approve?(zh()?"重新批准":"Approve"):t("sync.revokeMember"),()=>memberChange(row,approve));
     }}/>}
   </Row>)}
  </>);
 }
 function manual(join=false){
  if(!secureAddress(value("address"))&&!/^http:\/\/(?:[\d.]+|\[[\da-f:]+\])(?::\d{1,5})?\/?$/i.test(value("address")))return invalid("address");
  if(!/^[a-f\d]{64}$/i.test(value("serverKey")))return invalid("serverKey");
  return request(join?"connection.join":"connection.write",{address:value("address"),serverKey:value("serverKey").toLowerCase()});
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
  dialog(scope,"sync-review",t("sync.modePreflight"),520,()=> <>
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
  dialog(scope,action,label,480,()=> <Label text={value}/>);
 };

 const modes=["none","hub","s3"];
 const mobile=scope.seed.mobile;
 return <Group title={t("sync.settingsTitle")} titleInset={mobile?4:undefined}>
  <Row first title={t("sync.modeLabel")} minHeight={mobile?60:undefined} horizontalPadding={mobile?16:undefined}><Segments syncMobile={mobile} options={[t("sync.modeDisabled"),t("sync.dataHub"),t("sync.relayTitle")]} selected={modes.indexOf(target())} change={index=>selected.set(modes[index])}/></Row>
  {target()==="none"&&<Row title={t("sync.syncStatus")} minHeight={mobile?52:undefined} horizontalPadding={mobile?16:undefined}><Pill flat={mobile} text={t("sync.modeLocalOnly")}/></Row>}
  {target()==="hub"&&<>
   <Row title={t("sync.syncStatus")} detail={hub.value().location?.address??hub.value().address}><Label text={hub.value().role}/></Row>
   {!!hub.value().serverKey&&<Row title={t("sync.hubFingerprint")} detail={hub.value().serverKey}/>}
   {hub.value().canToggle&&<Toggle disabled={hub.disabled()||!props.eligible} title={t("sync.hostOnThisDevice")} checked={hub.value().hostEnabled} change={enabled=>request("authority.enable",{enabled})}/>}
   {hub.value().canEnable&&!hub.value().canToggle&&<Button label={t("sync.enableDataHub")} disabled={!props.eligible} press={()=>request("authority.enable")}/>}
   {hub.value().spaceJoinPending&&<Row title={zh()?"重新打开应用以完成加入":"Reopen the app to finish joining"}/>}
   <Toggle title={zh()?"暂停同步":"Pause sync"} checked={hub.value().paused} disabled={hub.disabled()} change={paused=>request("connection.pause",{paused})}/>
   <Row><Button label={t("settings.syncNow")} disabled={!props.eligible||hub.disabled()||hub.value().paused} press={()=>request("connection.check")}/>
    <Button label={zh()?"同步成员":"Members"} press={()=>members(false)}/>
    <Button label={t("sync.chooseHubDevice")} disabled={!props.eligible} press={()=>members(false,true)}/>
   </Row>
   {field("address",t("sync.hubAddress"))}{field("serverKey",t("sync.hubFingerprint"),false,64)}
   <Row><Button label={t("sync.bindDataHub")} disabled={!props.eligible||hub.disabled()} press={()=>manual()}/>
    {hub.value().canJoinEmptySpace&&!hub.value().spaceJoinPending&&<Button label={t("sync.joinEmptySpace")} disabled={!props.eligible||hub.disabled()} press={()=>manual(true)}/>}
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
      dialog(scope,"invitation",t("sync.relayInvitation"),480,()=> <Label text={invitation}/>);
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
 const mobile=scope.seed.mobile;
 const overview=guarded<Record<string,number>>(scope,"status",async()=>{
  const status=await call<Record<string,number>>("status.read");
  if(status.protocol!==2||metrics.some(key=>!Number.isSafeInteger(status[key])||status[key]<0))throw Error("invalid_sync_status");
  return status;
 },{});
 const metricWidth=signal(0),inset=()=>scope.seed.mobile?16:20;
 const metricSize=()=>{
  const available=Math.max(1,metricWidth()-2*inset());
  const columns=Math.min(metrics.length,Math.max(1,Math.floor((available+12)/124)));
  return (available-12*(columns-1))/columns;
 };
 const account=guarded<AccountState>(scope,"sync-account",()=>invoke("platform.account.status",{context:scope.current().context}),{signedIn:false,supported:false,entitlements:[]});
 const conflicts=guarded<{items:Conflict[]}>(scope,"conflicts",()=>call("conflicts.list"),{items:[]});
 return <View style={{gap:mobile?20:16}}>
  <Group title={t("sync.overview")} titleInset={mobile?4:undefined}>
   <Row first bold title={overview.phase()==="failed"?t("sync.statusUnavailable"):overview.disabled()?t("sync.loading"):"Sync v2"} minHeight={mobile?60:undefined} horizontalPadding={mobile?16:undefined}>
    {overview.phase()==="failed"&&<Button variant="text" label={t("sync.retry")} press={overview.refresh}/>}
    <Button variant="text" fontSize={mobile?12.5:undefined} color={mobile?theme()["text-secondary"]:undefined} label={t("sync.maintenance")} press={()=>maintenance(scope)}/>
   </Row>
   {!overview.disabled()&&<View class="flex-row flex-wrap" onLayout={event=>metricWidth.set(event.bounds.size.width)} style={{columnGap:12,rowGap:14,paddingHorizontal:inset(),paddingTop:mobile?0:12,paddingBottom:19}}>
   {metrics.map(key=><View style={{width:metricSize(),gap:4}}>
    <Label small text={t("sync."+key)}/><Label bold text={String(overview.value()[key]??"…")}/>
   </View>)}</View>}
  </Group>
  <Group title={t("sync.reeflatAccount")} titleInset={mobile?4:undefined}>
   <Row first title={t(account.value().signedIn?"account.signedIn":"account.signedOut")} minHeight={mobile?60:undefined} horizontalPadding={mobile?16:undefined}><Button variant="text" fontSize={mobile?12.5:undefined} color={mobile?theme()["text-secondary"]:undefined} label={t("account.accountLink")} trailingIcon={mobile?undefined:"reeflat-chevron-right"} press={()=>scope.select("account")}/></Row>{account.feedback()}
  </Group>
  <SyncMode scope={scope} eligible={account.value().signedIn&&account.value().entitlements.includes("selfHostedMultiDevice")}/>
  <Group title={t("sync.syncConflicts")} titleInset={mobile?4:undefined}>
   {!conflicts.disabled()&&!conflicts.value().items.length&&<Row first title={t("sync.noConflicts")} minHeight={mobile?52:undefined} horizontalPadding={mobile?16:undefined}/>}
   {conflicts.value().items.map(item=><Row first title={item.name}>{item.versions.filter(version=>!version.local).map(version=><Button variant="text" label={scope.locale()==="zh"?"查看版本":"Review versions"} press={()=>compare(scope,item,version,conflicts.refresh)}/>)}</Row>)}
   {conflicts.feedback()}
  </Group>
 </View>;
}
