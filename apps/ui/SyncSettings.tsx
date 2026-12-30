import {View,Scroll,windowSize,signal,effect,cleanup,type ViewRef} from "nsh";
import {presentLayer} from "./LayerHost";
import {shellTitlebar,Button,confirmAction} from "./ShellControls";
import {allocate,invoke,updateSyncAttention,type SyncNotice} from "./workbench";
import {Group,native,Pill,Warning,Row,SettingSwitch,Field,Label,Segments,message,dialog,closeDialog,localTime,copyText,type Page,type SettingsScope} from "./SettingsControls";
import {eligible as hasAccess,watchSettings,type AccountState} from "./account-state";
import {appearanceTokens as theme} from "./native-appearance";
import {secureAddress} from "./ServiceSettings";
import {TextMergeReview} from "./markdown/MergeReview";
import {scanVersions,mergeFrames} from "./markdown/merge-stream";
import {formatCapacity} from "./view-resources";

const metrics=["received","materialized","pendingMaterialization","conflicts","validationFailed","pendingSend","pendingReceive"];
type Maintenance={role:string;stage:string;sealSeq?:string;sealHash?:string;decisionId?:string;canManage:boolean;pending:number;unknown:number;conflicts:number;drafts:number;members?:{deviceId:string;platform:string;state:string;displayName?:string;status?:string}[];imports?:{id:string;deviceId:string;count:number}[]};
type Version={content?:object;size?:number;versionId?:string;transactionId:string;local:boolean;deleted:boolean};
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
   const key=mode==="save"?"saveDifferenceFailed":mode==="read"?"maintenanceUnavailable":code==="forbidden"?"maintenanceApproval":code==="sync_switch_unsettled"?"modeResolveFirst":code==="conflict"?"maintenanceChanged":mode==="upload"||["invalid_argument","incompatible_root","body_too_large","sync_object_integrity"].includes(code)?"invalidDifference":"maintenanceUnknown";
   error.set(t("sync."+key));
   try{status.set(await read());}catch{status.set({...status(),stage:"",role:"none",canManage:false});}
  }finally{busy.set(false);progress.set(undefined);}
 };
 const refresh=()=>run("read",async()=>status.set(await read()));
 const memberName=(deviceId?:string)=>{
  const members=status().members??[],index=members.findIndex(member=>member.deviceId===deviceId);
  if(index<0)return "";
  return members[index].displayName||(scope.locale()==="zh"?"设备 ":"Device ")+(index+1);
 };
 const confirm=(action:Action,deviceId?:string,upload?:Upload)=>{
  const decisionId=action==="seal"?undefined:status().decisionId;
  const question=t("sync.confirm"+action[0].toUpperCase()+action.slice(1),memberName(deviceId));
  const review=upload?[upload.name,formatCapacity(upload.size),question].join("\n"):question;
  confirmAction(scope.locale(),review,t(action==="import"?"sync.importDifference":"sync."+action),()=>run("change",async()=>{
   status.set(await call<Maintenance>("maintenance.change",{action,decisionId,deviceId,id:upload?.id}));
  }));
 };
 const transfer=async<T,>(operation:string,input:object={})=>{
  if(!scope.seed.desktop&&!scope.seed.android)return native<T>(operation,input);
  progress.set(0);
  let live=true;
  const timer=setInterval(()=>void native<number|null>("difference.progress").then(value=>{if(live&&value!==null)progress.set(value);}).catch(()=>{}),120);
  try{return await native<T>(operation,input);}finally{live=false;clearInterval(timer);}
 };
 const upload=()=>run("upload",async()=>{
  const selected=await transfer<Upload|false>("difference.upload");
  if(selected)confirm("import",undefined,selected);
 });
 const save=()=>run("save",async()=>{
  const item=archive();
  if(!item||!item.size)throw Error("invalid_argument");
  await transfer("application.save",{kind:"difference",id:item.id});
 });
 const admin=()=>status().role==="hub"&&status().canManage;
 const blocked=()=>!!(status().members?.some(member=>member.state==="waiting")||status().pending||status().unknown||status().conflicts);
 await refresh();
 presentLayer({key:"maintenance",kind:"modal",placement:"center",titlebar:shellTitlebar(),beforeClose:()=>!busy(),content:()=> <View role="dialog" accessibilityLabel={t("sync.maintenance")} style={{width:Math.min(560,windowSize().width-48),maxHeight:windowSize().height-120,paddingHorizontal:20,paddingVertical:16,borderRadius:10,borderWidth:1,borderColor:theme()["border-soft"],backgroundColor:theme()["dialog-bg"]}}>
  <Scroll style={{flexShrink:1}}><View style={{gap:16,width:Math.min(518,windowSize().width-90)}}>
  <View style={{alignItems:"flex-start",paddingVertical:8,gap:8,borderBottomWidth:1,borderColor:theme()["border-soft"]}}>
   <Label bold text={status().stage?heading():""}/>
   <Button variant="text" height={scope.seed.mobile?44:24} fontSize={12} color={theme()["text-secondary"]} disabled={busy()} label={t("sync.refresh")} press={refresh}/>
  </View>
  {status().role!=="none"&&<>
   <View>
    {status().sealHash&&<View class="flex-row items-start" style={{gap:12,paddingVertical:8,borderBottomWidth:1,borderColor:theme()["border-soft"]}}>
     <View style={{width:44}}><Label text={t("sync.sealPoint")}/></View>
     <View style={{flex:1}}><Label text={heading()}/></View>
    </View>}
   {(["pending","unknown","conflicts","drafts"] as const).map(key=><View class="flex-row items-center justify-between" style={{minHeight:37,borderBottomWidth:1,borderColor:theme()["border-soft"]}}><Label text={t(key==="conflicts"?"sync.conflicts":"sync.mode"+key[0].toUpperCase()+key.slice(1))}/><Label text={String(status()[key])}/></View>)}
   </View>
   {status().members?.map(member=><View class="flex-row items-center justify-between">
    <View style={{flex:1}}><Label text={memberName(member.deviceId)}/><Label small text={t("sync."+member.state)}/></View>
    {admin()&&member.state==="waiting"&&status().stage==="sealed"&&<Button height={scope.seed.mobile?44:36} variant="ghost" color={theme().danger} fontSize={13} disabled={busy()} label={t("sync.retire")} press={()=>confirm("retire",member.deviceId)}/>}
   </View>)}
   {status().role==="hub"&&!admin()&&<Label text={t("sync.maintenanceApproval")+" "+t("sync.maintenanceReview")}/>}
   {admin()&&status().stage==="sealed"&&blocked()&&<Label text={t("sync.maintenanceBlocked")}/>}
   <View class="flex-row flex-wrap justify-end" style={{gap:8}}>
    {admin()&&status().stage==="pending"&&<Button height={scope.seed.mobile?44:30} fontSize={13} disabled={busy()} label={t("sync.seal")} press={()=>confirm("seal")}/>}
    {admin()&&status().stage==="sealed"&&<Button height={scope.seed.mobile?44:30} fontSize={13} disabled={busy()||blocked()} label={t("sync.activate")} press={()=>confirm("activate")}/>}
    {admin()&&status().stage==="active"&&<Button height={scope.seed.mobile?44:30} fontSize={13} disabled={busy()} label={t("sync.importDifference")} press={upload}/>}
    {status().role==="client"&&<Button height={scope.seed.mobile?44:30} fontSize={13} disabled={busy()} label={t("sync.exportDifference")} press={()=>run("change",async()=>archive.set(await call<Difference>("maintenance.change",{action:"export"})))}/>}
    {status().role==="client"&&archive()&&<Button height={scope.seed.mobile?44:30} fontSize={13} disabled={busy()} label={t("sync.saveDifference")} press={save}/>}
   </View>
   {archive()&&status().role==="client"&&<Label small text={t("sync.exportReady")+" "+archive()?.path}/>}
   {status().imports?.map(item=><View><Label bold text={t("sync.reviewImport",item.count)}/><Label text={scope.locale()==="zh"?"已导入差异包":"Difference imported"}/></View>)}
  </>}
  {progress()!==undefined&&<Label text={t("sync.differenceProgress",progress()??0)}/>}
  {!!error()&&<View style={{padding:16,gap:10}}><Warning text={error()}/></View>}
  </View></Scroll>
 </View>});
}
export async function* readVersionFrames(fileId:string,readChunk:(offset:number)=>Promise<Chunk>){
 const decoder=new TextDecoder("utf-8",{fatal:true,ignoreBOM:true});
 let size:number|undefined,offset=0;
 for(;;){
  const chunk=await readChunk(offset);
  const body=atob(chunk.contentBase64);
  size??=chunk.size;
  if(chunk.fileId!==fileId||chunk.offset!==offset||!Number.isSafeInteger(size)||chunk.size!==size||body.length>65536||offset+body.length>size)throw Error("invalid_version_chunk");
  offset+=body.length;
  const last=chunk.nextOffset===null;
  if(last?offset!==size:chunk.nextOffset!==offset||!body.length||offset>=size)throw Error("invalid_version_size");
  yield decoder.decode(Uint8Array.from(body,c=>c.charCodeAt(0)),{stream:!last});
  if(last)return;
 }
}
type MergeProof={format:string;ticket:string;bytes:string;sha256:string;heads:string;baseFingerprint:string};
type Staged={requestId:string;status:string;selection:{offset:string;upload?:string;candidate?:MergeProof}};
type CandidateText=string|AsyncIterable<string>;
async function* stagingFrames(body:CandidateText){
 let pending="";
 for await(const text of typeof body==="string"?[body]:body){
  pending+=text;
  let start=0;
  while(pending.length-start>4096){
   const end=start+(/[\ud800-\udbff]/.test(pending[start+4095])?4095:4096);
   yield {part:pending.slice(start,end),finish:false};
   start=end;
  }
  pending=pending.slice(start);
 }
 yield {part:pending,finish:true};
}
export async function stageMergeText(body:CandidateText,requestId:string,heads:string,write:(frame:object)=>Promise<Staged>){
 const encoder=new TextEncoder(),check=new TextDecoder("utf-8",{fatal:true,ignoreBOM:true});
 let offset=0,upload:string|undefined;
 for await(const {part,finish} of stagingFrames(body)){
  const bytes=encoder.encode(part);
  if(check.decode(bytes)!==part)throw Error("invalid_version_chunk");
  const result=await write({action:"stage",offset:String(offset),chunk:bytes64(bytes),finish,...(upload?{upload}:{})});
  offset+=bytes.length;
  const next=result.selection;
  if(result.requestId!==requestId||result.status!=="staged"||next.offset!==String(offset))throw Error("invalid_version_chunk");
  if(finish){
   const proof=next.candidate;
   if(proof?.format!=="managed-merge-candidate-v1"||proof.bytes!==String(offset)||!proof.ticket||proof.heads!==heads||!proof.baseFingerprint||!proof.sha256)throw Error("invalid_version_chunk");
   return proof;
  }
  if(!next.upload||next.upload===upload)throw Error("invalid_version_chunk");
  upload=next.upload;
 }
 throw Error("invalid_version_chunk");
}
async function compare(scope:SettingsScope,item:Conflict,candidate:Version,after:()=>Promise<void>){
 const call=client(scope),t=message(scope);
 let stopped=false;
 const read=(transactionId?:string)=>readVersionFrames(item.fileId,offset=>{
  if(stopped)throw Error("closed");
  return call<Chunk>("conflicts.version",{fileId:item.fileId,fingerprint:item.fingerprint,transactionId,offset});
 });
 const own=item.versions.find(version=>version.local);
 if(!own)throw Error("conflict");
 const documents=signal<Awaited<ReturnType<typeof scanVersions>>>(own.content&&candidate.content?{length:0,sections:[{start:0,end:0,versions:{base:"",local:JSON.stringify(own.content,null,2),remote:JSON.stringify(candidate.content,null,2)}}]}:null);
 const section=signal(0),edits:string[]=[],wholeOnly=signal(false);
 const baseVersionId=own.versionId;
 const readError=signal(false);
 const review=async()=>{
  if(busy()||unknown())return;
  busy.set(true);readError.set(false);
  try{
   const plan=own.deleted||candidate.deleted?null:await scanVersions(read(),read(own.transactionId),read(candidate.transactionId));
   if(!stopped){
    if(!plan?.sections.length)wholeOnly.set(true);
    else documents.set(plan);
   }
  }catch(reason){
   if(!stopped){
    if(reason instanceof Error&&reason.message==="not_found")wholeOnly.set(true);
    else readError.set(true);
   }
  }
  finally{busy.set(false);}
 };
 const receipt={requestId:await allocate(),fileId:item.fileId,conflictFingerprint:item.fingerprint,transactionId:candidate.transactionId};
 const unknown=signal(false),busy=signal(false);
 async function apply(body?:CandidateText,transactionId=candidate.transactionId){
  if(busy()||unknown())return;
  receipt.transactionId=transactionId;
  await resolve(body);
 }
 async function resolve(body?:CandidateText){
  if(busy())return;
  busy.set(true);
  let submitted=false;
  try{
   type Outcome={requestId:string;status:string;published:boolean};
   const proof=body===undefined?undefined:await stageMergeText(body,receipt.requestId,receipt.conflictFingerprint,frame=>call<Staged>("conflicts.resolve",{...receipt,baseVersionId,...frame}));
   submitted=true;
   let result=await call<Outcome>(unknown()?"conflicts.outcome":"conflicts.resolve",{...receipt,...(proof?{candidate:proof}:{})});
   for(const delay of [150,350,700,1200,1800]){
    if(result.requestId!==receipt.requestId||result.status!=="unknown")break;
    await new Promise(done=>setTimeout(done,delay));
    result=await call<Outcome>("conflicts.outcome",receipt);
   }
   if(result.requestId!==receipt.requestId||result.status!=="confirmed"||!result.published)throw Error("unknown");
   await closeDialog();await after();
  }catch{
   if(!submitted)throw Error(t("sync.theConflictChangedRefreshTheVersions"));
   unknown.set(true);throw Error(t("sync.recoveryIsUnconfirmedCheckTheOriginalRequest"));
  }
  finally{busy.set(false);}
 }
 const choices=()=> <View class="flex-row flex-wrap" style={{gap:16}}>
    <Button variant="text" label={t("sync.keepCurrentVersion")} disabled={busy()||unknown()} press={()=>apply(undefined,own.transactionId)}/>
    <Button variant="text" label={t("sync.keepOtherVersion")} disabled={busy()||unknown()||candidate.deleted&&!candidate.content} press={()=>apply()}/>
   </View>;
 function changeAt(plan:NonNullable<ReturnType<typeof documents>>,index:number){
  const last=index===plan.sections.length-1;
  const accept=async (body:string)=>{
   if(section()!==index||stopped||busy()||unknown())return;
   edits[index]=body;
   if(last)await apply(mergeFrames(read(),plan,edits));
   else section.set(index+1);
  };
  return <>{(plan.sections.length>1||plan.sections[index].start!==0||plan.sections[index].end!==plan.length)&&<Label text={t("markdown.reviewRegion",index+1,plan.sections.length)}/>}
   <TextMergeReview sides={{local:t("sync.currentVersion"),remote:t("sync.incomingVersion")}} locale={scope.locale()} {...plan.sections[index].versions} onApply={accept} more={!last} canApply={!!own&&!own.content&&!unknown()&&!busy()}>
   {choices()}
   </TextMergeReview></>;
 }
 dialog(scope,"merge-review",item.name,740,()=>{
  return <>{documents()?changeAt(documents()!,section()):<>
   {[own,candidate].map(version=><Label text={t(version.local?"sync.currentVersion":"sync.incomingVersion")+(version.size===undefined?"":" · "+formatCapacity(version.size))}/>)}
   {choices()}
   {wholeOnly()?<Warning text={t("markdown.chooseVersion")}/>:<Button variant="text" label={t(busy()?"sync.loading":"sync.manualMerge")} disabled={busy()||unknown()} press={review}/>}
   {readError()&&<Warning text={t("sync.couldNotReadThisVersionSelectItAgain")}/>}
  </>}
  {unknown()&&<Button label={t("settings.checkState")} disabled={busy()} press={()=>resolve()}/>}</>;
 },()=>{stopped=true;return true;});
}
function restoreFailure(code:string,zh:boolean){
 const messages=[
  ["device_restore_invalid","设备信息无效，请检查应用版本。","Invalid device information. Check your app version."],
  ["device_restore_login","请在原设备重新登录后再恢复。","Sign in again on the original device."],
  ["device_restore_unsupported","账号服务尚不支持设备恢复。","The account service does not support device recovery."],
  ["device_restore_denied","无法恢复此设备。请核对原账号和设备授权。","This device cannot be restored. Check its account and authorization."],
  ["device_restore_busy","账号服务繁忙，请稍后再试。","Account service is busy. Try again later."],
  ["device_restore_unavailable","账号服务暂时不可用，请稍后再试。","Account service unavailable. Try again later."]
 ];
 return messages.find(row=>code.includes(row[0]))?.[zh?1:2];
}
type SyncMode="none"|"hub"|"bucket";
type LanStats={enabled:boolean;originBytes?:string;peerBytes?:string;localBytes?:string;servedBytes?:string;fallbacks:number;handshakeMs:number;queueMs:number};
type Verification={bytes?:string;originBytes?:string;peerBytes?:string;elapsedMs:number;requests:number;storageMs:number};
export function formatLanBytes(bytes:string|undefined,locale:"zh"|"en",stack=false){
 const zh=locale==="zh";
 if(typeof bytes!=="string"||!/^(?:0|[1-9][0-9]{0,19})$/.test(bytes)||bytes.length===20&&bytes>"18446744073709551615")return zh?"未知":"Unknown";
 const exact=bytes.replace(/\B(?=(?:[0-9]{3})+(?![0-9]))/g,",")+" B";
 if(bytes.length<4||bytes.length===4&&bytes<"1024")return exact;
 return (zh?"约 ":"About ")+formatCapacity(bytes)+(stack?"\n":" · ")+exact;
}
type LanResult={lan:LanStats;verified?:Verification};
export type Connection={
 mode:SyncMode;local:SyncMode;kind:"s3"|"webdav"|"";active:boolean;paused:boolean;revoked:boolean;unlock:boolean;moved:boolean;
 canHost:boolean;source:boolean;term:number;memberGen:number;revision:number;generation:number;dirty:number;conflicts:number;
 canCancel?:boolean;canRetry?:boolean;pending:boolean;unconfirmed?:boolean;cancelled?:boolean;weak:boolean;offline:boolean;empty:boolean;
 legacyRelay?:boolean;lan?:LanStats;
};
export type Hosting={role:string;active:boolean;configured:boolean;changed?:boolean;blank?:boolean;revoked?:boolean;remoteAddress:string;progress:Record<string,number>};
type Preview={space:string;updated:number|string;revision:number;digest:string};
type Outcome={restart?:boolean;targetDir?:string;spaceId?:string};
type StorageReport={complete:boolean;objects:number;retained:number;candidates:number;owned:number;removed:number;removedBytes:string;conditionalDelete:boolean};
const modes:SyncMode[]=["none","hub","bucket"];
export function Synchronization(props:Page&{initial:(owner?:string)=>Promise<[Connection,Hosting]>|undefined;collect:(check:()=>boolean)=>void;service:()=>void}){
 const scope=props.scope,zh=()=>scope.locale()==="zh",t=message(scope),s=(name:string,...args:(number|string)[])=>t("sync."+name,...args),call=client(scope);
 const context=scope.current().context,mobile=scope.seed.mobile;
 const created=signal<{targetDir:string;spaceId:string}|null>(null);
 const account=signal<AccountState|null>(null),connection=signal<Connection|null>(null),hub=signal<Hosting|null>(null);
 const mode=signal<SyncMode>("none"),busy=signal(false),error=signal(""),advanced=signal(false),restart=signal(false);
 const counters=signal<Record<string,number>>({}),conflicts=signal<Conflict[]>([]);
 const password=signal(""),confirmation=signal(""),previous=signal(""),remote=signal<string|null>(null);
 const previousWrong=signal(false),lan=signal<LanStats|null>(null),verified=signal<Verification|null>(null);
 const verifying=signal(false),lanError=signal("");
 let previousInput:ViewRef|undefined;
 const rotating=signal(false),continuing=signal(false),transferring=signal(false),bucketPreview=signal<Preview|null>(null);
 const storage=signal<Record<string,string>>({}),dav=signal(false),options=signal(false),virtual=signal(false),strong=signal<boolean|null>(null);
 const state=()=>connection()!,signed=()=>!!account()?.signedIn,eligible=()=>hasAccess(account());
 const inBucket=()=>state().local==="bucket",revoked=()=>state().revoked||!!hub()?.revoked,changed=()=>!!hub()?.changed&&!inBucket()&&!state().moved;
 const mounted=()=>state().local!=="none"||state().active||revoked()||state().moved||state().pending||changed();
 const hubSource=()=>state().source||hub()?.role==="hub";
 const storageName=()=>state().kind==="webdav"?"WebDAV":"S3";
 const address=()=>remote()??hub()?.remoteAddress??"";
 const caution=(text:string)=><View testID="sync-caution" style={{borderRadius:8,padding:16,gap:10,backgroundColor:theme()["warning-soft"]}}><Warning text={text}/></View>;
 type SpaceSummary={workspaces:number;panels:number;files:number;records:number};
 const preview=signal<{review:string;name:string;summary:SpaceSummary;local:SpaceSummary;blank:boolean;same:boolean;canPublish:boolean}|null>(null);
 const summary=(space:SpaceSummary)=>zh()?space.workspaces+" 个工作区，"+space.panels+" 个面板，"+space.files+" 个文件，"+space.records+" 条记录":space.workspaces+" workspaces, "+space.panels+" panels, "+space.files+" files, "+space.records+" records";
 const emptyHub=()=>{const space=preview()!.summary;return !(space.workspaces||space.panels||space.files||space.records);};
 const metricWidth=signal(0),inset=()=>scope.seed.mobile?16:20;
 const metricSize=()=>{
  const available=Math.max(1,metricWidth()-2*inset());
  const columns=Math.min(metrics.length,Math.max(1,Math.floor((available+12)/124)));
  return (available-12*(columns-1))/columns;
 };
 let alive=true,operation=0;
 cleanup(()=>{alive=false;operation++;});
 const editing=()=>!!(password()||confirmation()||previous()||preview()||bucketPreview()||Object.keys(storage()).length||remote()!==null);
 props.collect(editing);
 cleanup(()=>props.collect(()=>false));
 const owner=()=>account()?.account?.accountId;
 const occupied=()=>editing()||transferring()||rotating();
 const deferred=signal<SyncNotice|undefined>(undefined),accessLost=signal(false);
 const describe=(next:SyncNotice)=>next.revoked?s("revokedNotice"):next.blocked?s("signInToReeflat"):next.unlock?s("passwordChanged"):next.pending?s("modeSwitchPending"):next.moved?s("movedMethod"):next.paused?s("methodPaused"):t("settings.checkState");
 const reads=watchSettings(scope,"sync",owner,()=>busy()||occupied(),refresh,next=>{
  if(next.revoked||next.blocked){
   operation++;forget();clearVerification();advanced.set(false);conflicts.set([]);lan.set(null);
   deferred.set(undefined);accessLost.set(next.blocked);
   if(connection())connection.set({...state(),active:false,paused:true,revoked:next.revoked});
   return;
  }
  if(occupied()){deferred.set(next);return;}
  if(!busy()&&next.unlock&&connection())connection.set({...state(),active:false,paused:true,unlock:true});
 });
 function forget(){
  password.set("");confirmation.set("");previous.set("");previousWrong.set(false);preview.set(null);bucketPreview.set(null);storage.set({});remote.set(null);
  strong.set(null);virtual.set(false);options.set(false);rotating.set(false);continuing.set(false);error.set("");
 }
 function explain(reason:unknown){
  const code=reason instanceof Error?reason.message:String(reason),restore=restoreFailure(code,zh());
  if(restore)return restore;
  if(code==="rate_limited"||code==="account_busy")return zh()?"操作频繁，请稍后重试":"Please wait before trying again";
  if(code==="current_hub_online")return zh()?"请先切换数据中枢":"Switch hubs first";
  if(code==="entitlement_required")return zh()?"请核对自建同步服务状态":"Check your self-hosted sync access";
  if(code.includes("bucket_page_too_large"))return s("manifestTooLarge");
  if(code.includes("authentication_required"))return s("signInToReeflat");
  if(code.includes("device_revoked"))return s("revokedNotice");
  if(code==="forbidden")return s("deviceOrAccountAuthorizationDoesNotAllowThis");
  if(code==="sync_password_updated")return s("passwordChanged");
  if(code==="sync_password_mismatch")return s("passwordWrong");
  if(code==="missing_attachment")return s("noPublishedAttachment");
  if(code==="invalid_sync_configuration")return s("storageError");
  if(code==="sync_key_unavailable")return s("syncKeyUnavailable");
  if(code.includes("weak")||code.includes("strong_required"))return s("storageWeak");
  if(code.includes("integrity")||code.includes("signature"))return s("storageFailed");
  if(code.includes("precondition")||code.includes("stale"))return s("storageFresh");
  if(code.includes("occupied"))return s("modeOccupied");
  if(code.includes("bucket")||code.includes("storage"))return s("storageError");
  if(code.includes("pending")||code.includes("unsettled"))return s("modeResolveFirst");
  return (code.includes("merge_identity_conflict")?(zh()?"两边有相同标识的不同内容，合并已停止。本机数据已保留。":"Conflicting items share an ID. Merge stopped. Local data is intact."):code.includes("space_not_empty")?(zh()?"请使用空白数据空间加入":"Open an empty space to join"):code.includes("hub_not_found")?(zh()?"请先在另一台设备上设为中枢":"Set up a hub on another device first"):code.includes("hub_lease_expired")?(zh()?"中枢暂时离线，请稍后重试":"Hub offline. Try again."):code.includes("device_binding_conflict")?(zh()?"账号服务拒绝绑定此空间设备。同步已暂停，本地数据仍保留。":"The account service refused this device binding. Sync remains paused. Local data is safe."):code.includes("hub_selection_changed")?(zh()?"已有其他中枢，请先确认切换":"Another hub is active"):code.includes("entitlement")?(zh()?"请检查会员状态":"Check your membership"):(zh()?"未能开启同步，请检查连接后重试":"Could not enable sync. Check your connection."));
 }
 function clearVerification(){verified.set(null);lanError.set("");}
 async function refresh(){
  const ticket=reads.begin();
  if(!ticket)return;
  try{
   const identity=await invoke<AccountState>("platform.account.status",{context});
   if(!ticket.current())return;
   if(identity.account?.accountId!==owner()||!identity.signedIn){
    operation++;forget();created.set(null);connection.set(null);hub.set(null);advanced.set(false);conflicts.set([]);clearVerification();lan.set(null);
   }
   account.set(identity);ticket.adopted();
   if(!eligible()){connection.set(null);hub.set(null);clearVerification();return;}
   const [snapshot,hosting]=await (props.initial(owner())??Promise.all([call<Connection>("bucket.read"),call<Hosting>("hosting.read")]));
   if(!ticket.current())return;
   deferred.set(undefined);accessLost.set(false);
   const prior=connection();
   if(!prior||prior.mode!==snapshot.mode||prior.local!==snapshot.local||snapshot.term!==prior.term||snapshot.revoked!==prior.revoked){
    if(!occupied()||snapshot.revoked||hosting.revoked)forget();
    clearVerification();mode.set(snapshot.mode);dav.set(snapshot.kind==="webdav");
   }
   hub.set(hosting);connection.set(snapshot);lan.set(snapshot.lan??null);
   const totals=hosting.progress??{};
   const count=Math.max(snapshot.conflicts,totals.conflicts??0);
   counters.set(totals.protocol===2&&metrics.every(key=>Number.isSafeInteger(totals[key])&&totals[key]>=0)?totals:{});
   updateSyncAttention(context,snapshot.legacyRelay||mounted()&&!!(revoked()||changed()||snapshot.moved||snapshot.pending||snapshot.unlock||snapshot.weak||count||totals.validationFailed),!!(count||totals.validationFailed));
   if(!count||scope.seed.browser&&!mobile){conflicts.set([]);return;}
   const list=await call<{items:Conflict[]}>("conflicts.list");
   if(ticket.current())conflicts.set(list.items);
  }catch(reason){if(ticket.current())error.set(connection()?explain(reason):s("statusUnavailable"));}
  finally{ticket.finish();}
 }
 effect(()=>{if(scope.active()!=="sync")clearVerification();});
 async function perform(task:(current:()=>boolean)=>Promise<Outcome|void>,commit=true,onFailure?:(reason:unknown)=>boolean){
  if(!alive||busy()||!reads.visible())return;
  if(deferred()){error.set(describe(deferred()!));return;}
  if(scope.writing.has("sync-devices")){error.set(s("modeSwitchPending"));return;}
  const ticket=++operation,identity=owner();
  const current=()=>ticket===operation&&reads.visible()&&identity===owner();
  reads.invalidate(false);busy.set(true);scope.writing.add("sync");error.set("");
  try{
   const result=await task(current);
   if(!current()){if(commit)reads.invalidate();return;}
   if(!commit)return;
   forget();
   if(transferring()){transferring.set(false);await closeDialog();if(!current())return;}
   if(result&&result.targetDir&&result.spaceId)created.set({targetDir:result.targetDir,spaceId:result.spaceId});
   if(result&&result.restart){restart.set(true);return;}
   await refresh();
  }catch(reason){
   if(!current()||onFailure?.(reason))return;
   const description=explain(reason);
   if(commit)await refresh();
   if(current())error.set(description);
  }finally{busy.set(false);scope.writing.delete("sync");}
 }
 const reopen=()=>native("lifecycle.startup",{safe:false});
 const bucket=<T,>(action:string,fields:object={})=>call<T>("bucket.change",{action,...fields});
 function checkPrevious(reason:unknown){
  if(!(reason instanceof Error)||reason.message!=="sync_old_password_mismatch")return false;
  previousWrong.set(true);
  requestAnimationFrame(()=>{if(alive&&scope.active()==="sync"&&rotating()&&previousWrong())previousInput?.focus();});
  return true;
 }
 const change=(action:string,fields:object={})=>perform(()=>bucket<Outcome>(action,fields),true,action==="rotate"?checkPrevious:undefined);
 const local=()=>confirmAction(scope.locale(),s("modeTurnOff"),s("onlyLocal"),()=>changed()?save("detach"):change("local"));
 const copy=()=>confirmAction(scope.locale(),s("copyWarning"),s("copyConfirm"),()=>change("copy"));
 const replace=(local:boolean)=>confirmAction(scope.locale(),local?(zh()?"中枢现有数据将被本机内容替换。":"Replace the content on the hub with local data?"):(zh()?"本机现有数据将被中枢内容替换。":"Replace local content with data from the hub?"),zh()?"确认替换":"Replace",()=>save(local?"publish":"replace"));
 function save(action:string){
  if(action==="preview")return perform(async current=>{
   const result=await call<ReturnType<typeof preview>>("hosting.activate",{action,password:password()});
   if(current()){preview.set(result);password.set("");}
  },false);
  if(action==="detach"||action==="resume")return perform(()=>call<Outcome>("hosting.activate",{action}));
  if(action==="receiveHosting")return perform(()=>call<Outcome>("hosting.activate",{action,password:password(),remoteAddress:address().trim()}));
  if(["host","address"].includes(action))return perform(()=>call<Outcome>("hosting.activate",{password:action==="address"?"":password(),currentPassword:"",remoteAddress:address().trim()}));
  return perform(async current=>{
   await call("hosting.activate",{action,review:preview()!.review});
   if(current())await reopen();
  });
 }
 const primary=(label:string,press:()=>unknown,disabled?:()=>boolean)=><Button height={44} variant="primary" label={label} disabled={busy()||!!disabled?.()} press={press}/>;
 const link=(label:string,press:()=>unknown)=><Button height={44} variant="text" label={label} disabled={busy()} press={press}/>;
 const field=(label:string,value:()=>string,set:(value:string)=>void,secret=false,limit=512)=><View style={{gap:4}}>
  <Label small text={label}/><Field height={44} label={label} placeholder="" autoCorrect={false} secret={secret} value={value()} set={set} disabled={busy()} limit={limit}/>
 </View>;
 const secret=(label="passwordLabel")=>field(s(label),password,next=>{password.set(next);bucketPreview.set(null);},true);
 const passwordIssue=()=>!password()?"":Array.from(password()).length<8?s("passwordTooShort"):rotating()&&password()===previous()?s("passwordUnchanged"):confirmation()&&password()!==confirmation()?s("passwordsDiffer"):"";
 const invalid=()=>!password()||!confirmation()||!!passwordIssue()||rotating()&&(!previous()||previousWrong());
 const setPassword=()=> <>
  {rotating()&&<View style={{gap:4}}>
   <Label small text={s("oldLocalPassword")}/>
   <Field height={44} label={s("oldLocalPassword")} placeholder="" autoCorrect={false} secret value={previous()} disabled={busy()} limit={512}
    bind={node=>previousInput=node} error={previousWrong()?s("oldPasswordWrong"):undefined} set={value=>{previous.set(value);previousWrong.set(false);}}/>
  </View>}
  {secret(rotating()?"newLocalPassword":"setLocalPassword")}
  {field(s(rotating()?"confirmNewPassword":"confirmLocalPassword"),confirmation,confirmation.set,true)}
  <Label small text={passwordIssue()||s("privatePassword")} color={passwordIssue()?theme().warning:theme()["text-muted"]}/>
 </>;
 const storageValue=(key:string)=>storage()[key]??(key==="prefix"?"reeflat":key==="region"?"us-east-1":"");
 function resetProbe(){strong.set(null);bucketPreview.set(null);error.set("");}
 const entry=(key:string,label:string,secret=false)=>field(label,()=>storageValue(key),value=>{resetProbe();storage.set({...storage(),[key]:value});},secret,key==="sessionToken"?8192:1024);
 const endpoint=()=>storageValue("endpoint").trim();
 const secure=()=>secureAddress(endpoint())||/^http:\/\/(?:127\.0\.0\.1|\[::1\])(?::\d{1,5})?(?:\/[^\s?#]*)?$/.test(endpoint());
 const configured=()=>secure()&&["prefix",...(dav()?["username","password"]:["bucket","region","accessKeyId","secretAccessKey"])].every(key=>!!storageValue(key).trim());
 function destination(){
  const value=storageValue,pin=value("certificateSha256").trim().toLowerCase(),token=value("sessionToken");
  return {
   location:{kind:dav()?"webdav":"s3",endpoint:endpoint(),prefix:value("prefix").trim(),...(pin?{certificateSha256:pin}:{}),...(dav()?{}:{bucket:value("bucket").trim(),region:value("region").trim(),virtualHosted:virtual()})},
   credentials:dav()?{username:value("username"),password:value("password")}:{accessKeyId:value("accessKeyId").trim(),secretAccessKey:value("secretAccessKey"),...(token?{sessionToken:token}:{})}
  };
 }
 const probe=()=>perform(async current=>{
  resetProbe();
  try{
   const result=await bucket<{strong:boolean}>("probe",destination());
   if(current())strong.set(result.strong===true);
  }catch(reason){if(!current())return;if(String(reason).includes("weak"))strong.set(false);else throw Error("storage_probe");}
 },false);
 const previewStorage=()=>perform(async current=>{
  const result=await bucket<Preview>("preview",{...destination(),password:password()});
  if(!current())return;
  if(!result.digest)throw Error("bucket_integrity");
  bucketPreview.set(result);
 },false);
 function storageForm(action:"host"|"join"|"toBucket"){
  const ready=()=>strong()===true&&configured();
  return <>
   <Segments syncMobile={mobile} options={[s("storageS3"),"WebDAV"]} selected={dav()?1:0} disabled={busy()} change={index=>{if(!!index!==dav()){const resume=continuing();forget();continuing.set(resume);dav.set(!!index);}}}/>
   {entry("endpoint",s("storageEndpoint"))}
   {!!endpoint()&&!secure()&&caution(s("storageSecure"))}
   {!dav()&&<>{entry("bucket",s("storageBucket"))}{entry("region",s("storageRegion"))}</>}
   {entry("prefix",s("storagePrefix"))}
   {dav()?<>{entry("username",s("storageUser"))}{entry("password",s("storageSecret"),true)}</>:<>{entry("accessKeyId","Access key ID")}{entry("secretAccessKey","Secret access key",true)}</>}
   <Button variant="text" height={44} label={s("storageAdvanced")} selected={options()} disabled={busy()} press={()=>options.set(!options())}/>
   {options()&&<>
    {!dav()&&<>
     {entry("sessionToken",s("storageSessionToken"),true)}
     <Row first inset title={s("storageVirtualHosted")}><SettingSwitch touch title={s("storageVirtualHosted")} checked={virtual()} disabled={busy()} change={value=>{virtual.set(value);resetProbe();}}/></Row>
    </>}
    {entry("certificateSha256",s("storagePin"))}
   </>}
   <Button height={44} label={s("storageProbe")} disabled={busy()||!configured()} press={probe}/>
   {strong()===false&&caution(s("storageWeak"))}
   {ready()&&<>
    <Label text={s("storageStrong")} color={theme().success}/>
    {action==="host"?setPassword():secret()}
    {action==="join"?bucketPreview()?<>
     <Label bold text={bucketPreview()!.space}/>
     <Label small text={s("storageReview",bucketPreview()!.revision,localTime(bucketPreview()!.updated,scope.locale()))}/>
     {primary(zh()?"确认加入":"Confirm join",()=>change("join",{...destination(),password:password(),digest:bucketPreview()!.digest}))}
    </>:primary(s("storagePreview"),previewStorage,()=>!password()):primary(s(action==="host"?"storageHost":"transferConfirm"),()=>change(action,{...destination(),password:password()}),()=>action==="host"?invalid():!password())}
   </>}
  </>;
 }
 const addressField=()=>field(s("optionalHubAddress"),address,remote.set);
 const joining=()=>state().mode==="hub";
 const hubForm=()=> <>
   {preview()?<>
    <Label bold text={preview()!.name}/>
    <Label text={(zh()?"中枢 · ":"Hub · ")+summary(preview()!.summary)}/>
    {!preview()!.blank&&<Label text={(zh()?"本机 · ":"Local · ")+summary(preview()!.local)}/>}
    {preview()!.blank||preview()!.same?<Button height={44} variant="primary" label={busy()?(zh()?"正在同步…":"Syncing…"):(zh()?"确认加入":"Join")} disabled={busy()} press={()=>save("join")}/>:<>
     {!emptyHub()&&<Button height={44} variant="primary" label={zh()?"合并到一起":"Merge both spaces"} disabled={busy()} press={()=>save("merge")}/>}
     {preview()!.canPublish&&<Button height={44} variant={emptyHub()?"primary":undefined} label={emptyHub()?(zh()?"将本机空间托管到此中枢":"Host this space here"):(zh()?"以本机替换中枢":"Replace hub with local")} disabled={busy()} press={()=>emptyHub()?save("publish"):replace(true)}/>}
     {!emptyHub()&&<Button height={44} label={zh()?"以中枢替换本机":"Replace local with hub"} disabled={busy()} press={()=>replace(false)}/>}
    </>}
    <Button height={44} label={zh()?"取消":"Cancel"} disabled={busy()} press={()=>{preview.set(null);error.set("");}}/>
   </>:changed()?<>
    {caution(zh()?"中枢已换为其他数据空间。同步已暂停，本机原有数据已完整保留。":"The hub hosts a different space. Local data is safe.")}
    {primary(zh()?"查看新中枢并选择处理":"Review the new hub",()=>save("preview"))}
    {link(s("onlyLocal"),local)}
   </>:hub()?.role==="receiver"?<Label text={zh()?"正在等待另一台设备托管数据空间":"Waiting for a space from another device"}/>:joining()?<>
    {secret()}
    {primary(s(state().empty?"hubJoin":"hubSelect"),()=>save("preview"),()=>!password())}
   </>:!state().canHost||scope.seed.android?<Label text={zh()?"请先在电脑或 NAS 上设为数据中枢。":"Set up a data hub on a computer or NAS first."}/>:<>
    {setPassword()}
    {addressField()}
    {primary(s("hubCreate"),()=>save("host"),invalid)}
    {scope.seed.browser&&state().empty&&<Button height={44} label={zh()?"接收其他设备的数据空间":"Receive a space from another device"} disabled={busy()||invalid()} press={()=>save("receiveHosting")}/>}
   </>}
 </>;
 const setup=()=> <Group title={s("modeLabel")}>
  <View style={{padding:16,gap:10}}>
   <Segments syncMobile={mobile} options={[s("useLocal"),s("useHub"),s("useBucket")]} selected={modes.indexOf(mode())} disabled={busy()} change={index=>{if(modes[index]!==mode()){forget();mode.set(modes[index]);}}}/>
   {state().offline&&caution(s("offlineSource"))}
   {mode()==="none"?<Label small text={s("modeLocalOnly")}/>:state().mode!=="none"&&mode()!==state().mode?
    <Label text={s(state().mode==="hub"?"transferSource":"transferTarget")}/>:mode()==="hub"?hubForm():storageForm(state().mode==="bucket"?"join":"host")}
  </View>
 </Group>;
 const canSwitch=()=>inBucket()?state().canHost&&!scope.seed.android:state().source;
 const conflictCount=()=>Math.max(state().conflicts,counters().conflicts??0,conflicts().length);
 const pendingCount=()=>Math.max(state().dirty,counters().pendingSend??0);
 function transfer(){
  forget();transferring.set(true);
  dialog(scope,"change-sync-method",s("changeMethod"),500,()=> <>
   <Label bold text={inBucket()?s("toHub"):s("toStorage",dav()?"WebDAV":"S3")}/>
   <Label text={s("transferCounts",pendingCount(),conflictCount())}/>
   <Label small text={s("transferSteps")}/>
   {pendingCount()||conflictCount()?caution(s("transferBlocked")):inBucket()?<>
    {secret()}
    {primary(s("transferConfirm"),()=>change("toHub",{password:password()}),()=>!password())}
   </>:storageForm("toBucket")}
   {busy()&&<Label text={s("syncWorking")}/>}
   {!!error()&&caution(error())}
  </>,()=>{
   if(busy()&&transferring())return false;
   transferring.set(false);forget();return true;
  });
 }
 const unlock=()=> <>
  {secret("newLocalPassword")}
  {primary(s("resumeMethod"),()=>change("unlock",{password:password()}),()=>!password())}
 </>;
 const moved=()=>state().mode==="none"?<>
  {caution(s("movedMethod"))}
  {link(s("refresh"),()=>perform(refresh,false))}
 </>:<>
  {caution(s(state().mode==="hub"?"movedToHub":"movedToStorage"))}
  {!continuing()?primary(s("resumeMethod"),()=>continuing.set(true)):state().mode==="bucket"?storageForm("join"):<>
   {secret()}
   {primary(s("resumeMethod"),()=>change("continueHub",{password:password()}),()=>!password())}
  </>}
  {link(s("onlyLocal"),local)}
 </>;
 const needsVerification=()=>state().offline||state().weak||!state().active;
 const statusLabel=()=>s(state().paused?"methodPaused":needsVerification()?"verifyAgain":pendingCount()?"syncWorking":"syncConnected");
 const active=()=> <>
  <View class="flex-row items-center flex-wrap" style={{gap:10}}>
   <Pill warning={state().paused||needsVerification()} accent text={statusLabel()}/>
   <Label text={inBucket()?storageName()+" · "+s("useBucket"):s("useHub")}/>
   <View class="flex-1"/>
   {!state().paused&&<Button height={44} label={s("checkNow")} disabled={busy()} press={()=>change("check")}/>}
  </View>
  <Row title={s("syncOn")} inset first><SettingSwitch touch title={s("syncOn")} checked={!state().paused} disabled={busy()} change={enabled=>change(enabled?"resume":"pause")}/></Row>
  {state().weak&&caution(s("storageWeak"))}
  {state().offline&&<>
   {caution(s("offlineSource"))}
   {!created()&&link(s("newCopy"),copy)}
  </>}
  {!state().paused&&<>
   {inBucket()||hubSource()?rotating()?<>
    {setPassword()}
    {primary(s("updatePassword"),()=>change("rotate",{password:previous(),nextPassword:password()}),invalid)}
    {link(t("workbench.cancel"),forget)}
   </>:link(s("updatePassword"),()=>rotating.set(true)):needsVerification()&&unlock()}
   {!rotating()&&(canSwitch()?<Button height={44} disabled={busy()||state().weak||state().offline} label={s("changeMethod")} press={transfer}/>:<Label small text={s(inBucket()?"transferTarget":"transferSource")}/>)}
  </>}
 </>;
 const status=()=> <Group title={s("syncStatus")}>
  <View style={{padding:16,gap:10}}>
   {revoked()?<>
    {caution(s("revokedNotice"))}
    {inBucket()&&caution(s("revokeStorage"))}
    {primary(zh()?"重新授权并恢复同步":"Reauthorize and resume sync",()=>inBucket()?change("resume"):save("resume"))}
   </>:state().pending?<>
    {caution(s(state().unconfirmed?"modeUnconfirmed":"modeSwitchPending"))}
    {state().canRetry&&<>{secret()}{primary(s("retry"),()=>change("retry",{password:password()}),()=>!password())}</>}
    {state().canCancel&&link(s("transferCancel"),()=>change("cancel"))}
   </>:state().moved?moved():changed()||hub()?.role==="receiver"?hubForm():state().unlock?<>{caution(s("passwordChanged"))}{unlock()}</>:<>{state().cancelled&&caution(s("modeCancelled"))}{active()}</>}
  </View>
 </Group>;
 const storageReport=signal<(StorageReport&{source:Connection;reclaimed:boolean})|null>(null);
 const checkedStorage=()=>storageReport()?.source===connection()?storageReport():null;
 const inspectable=()=>!!connection()&&scope.current().context===context&&inBucket()&&!revoked()&&!state().moved&&!state().pending&&!state().paused&&!state().unlock&&!state().offline;
 const canClean=()=>inspectable()&&state().active&&!state().weak&&!!checkedStorage()?.complete&&!checkedStorage()?.reclaimed&&Number(checkedStorage()?.owned)>0;
 function inspectStorage(reclaim:boolean){
  if(!inspectable()||reclaim&&!canClean())return;
  const source=state();
  return perform(async current=>{
   storageReport.set(null);
   const result=await bucket<StorageReport>(reclaim?"reclaim":"analyze");
   if(current()&&source===connection())storageReport.set({...result,source,reclaimed:reclaim});
  },false);
 }
 const cleanStorage=()=>confirmAction(scope.locale(),s("confirmStorageCleanup"),t("settings.confirmCleanup"),()=>inspectStorage(true));
 const storageSummary=(report:StorageReport&{reclaimed:boolean})=><View style={{gap:4}}>
  {!report.complete&&<Warning text={t("settings.cleanupUnverified")}/>}
  {report.complete&&!report.reclaimed&&<>
   <Label small text={s("storageInventory",report.objects,report.retained)}/>
   <Label text={s("storageCandidates",report.candidates,report.owned)}/>
  </>}
  {report.reclaimed&&report.complete&&report.owned>0&&!report.conditionalDelete?<Warning text={s("storageNoDelete")}/>:report.reclaimed&&(report.complete||report.removed>0)&&<Label text={t("settings.cleanupRemoved",report.removed,formatCapacity(report.removedBytes))}/>}
 </View>;
 function updateLan(action:"refresh"|"lan"|"verify-attachment",enabled?:boolean){
  const source=state(),current=()=>alive&&connection()===source&&scope.current().context===context;
  return perform(async active=>{
   clearVerification();verifying.set(action==="verify-attachment");
   const result=action==="refresh"?await call<LanResult>("bucket.read",{scope:"lan"}):await bucket<LanResult>(action,action==="lan"?{enabled}:{});
   if(!active()||!current())return;
   lan.set(result.lan);
   if(advanced()&&scope.active()==="sync")verified.set(result.verified??null);
  },false,reason=>{if(current())lanError.set(explain(reason));return true;}).finally(()=>verifying.set(false));
 }
 const metric=(key:string,value:string)=><View style={{width:metricSize(),gap:4}}><Label small text={s(key)}/><Label bold text={value}/></View>;
 const traffic=(key:string,bytes?:string)=><View style={{width:metricWidth()-2*inset()<460?"100%":(metricWidth()-2*inset()-12)/2,gap:4}}><Label small text={s(key)}/><Label bold text={formatLanBytes(bytes,scope.locale(),true)}/></View>;
 const lanDetails=(stats:LanStats)=><Row stack horizontalPadding={inset()}>
  <Row first inset title={s("lanAcceleration")}>
   <SettingSwitch touch title={s("lanAcceleration")} checked={stats.enabled} disabled={busy()} change={value=>updateLan("lan",value)}/>
  </Row>
  <Label small text={s("lanTotals")}/>
  <View class="flex-row flex-wrap" style={{columnGap:12,rowGap:14}}>
   {traffic("lanOrigin",stats.originBytes)}
   {traffic("lanPeer",stats.peerBytes)}
   {traffic("lanLocal",stats.localBytes)}
   {traffic("lanServed",stats.servedBytes)}
   {metric("lanFallback",String(stats.fallbacks))}
   {metric("lanHandshake",stats.handshakeMs+" ms")}
   {metric("lanQueue",stats.queueMs+" ms")}
  </View>
  <View class="flex-row flex-wrap" style={{gap:8}}>
   <Button height={44} label={s(verifying()?"verifyingAttachment":"verifyAttachment")} disabled={busy()||!inspectable()||!state().active} press={()=>updateLan("verify-attachment")}/>
   {link(s("refreshTraffic"),()=>updateLan("refresh"))}
  </View>
  {verified()&&<View style={{gap:4}}>
   <Label text={s("attachmentVerified",formatLanBytes(verified()!.bytes,scope.locale()),verified()!.elapsedMs)} color={theme().success}/>
   <Label small text={s("attachmentSources",formatLanBytes(verified()!.originBytes,scope.locale()),formatLanBytes(verified()!.peerBytes,scope.locale()))}/>
   <Label small text={s("attachmentReads",verified()!.requests,verified()!.storageMs)}/>
  </View>}
  {!!lanError()&&caution(lanError())}
 </Row>;
 const details=()=> <>
  <Button height={44} variant="text" selected={advanced()} label={zh()?"高级与维护":"Advanced and maintenance"} press={()=>{clearVerification();advanced.set(!advanced());}}/>
  {advanced()&&<Group title={zh()?"同步进度":"Sync progress"}>
   <View class="flex-row flex-wrap" onLayout={event=>metricWidth.set(event.bounds.size.width)} style={{columnGap:12,rowGap:14,padding:inset()}}>
    {metrics.map(key=>metric(key,String(counters()[key]??"—")))}
   </View>
   {!inBucket()&&!scope.seed.android&&!state().moved&&!revoked()&&!changed()&&<View style={{padding:16,gap:10}}>
    {addressField()}
    <Button height={44} label={zh()?"保存地址":"Save address"} disabled={busy()||address()===(hub()?.remoteAddress??"")} press={()=>save("address")}/>
   </View>}
    {inBucket()&&lan()&&!revoked()&&!state().paused&&!state().pending&&!state().moved&&!state().unlock&&!state().weak&&lanDetails(lan()!)}
   {inspectable()&&<Row title={s("storageMaintenance")} stack>
    {checkedStorage()&&storageSummary(checkedStorage()!)}
    <View class="flex-row flex-wrap" style={{gap:8}}>
     <Button height={44} label={s("analyzeStorage")} disabled={busy()} press={()=>inspectStorage(false)}/>
     {canClean()&&<Button height={44} label={s("cleanStorage")} disabled={busy()} press={cleanStorage}/>}
    </View>
   </Row>}
   {!inBucket()&&!state().pending&&<Button height={44} variant="text" label={s("maintenance")} disabled={busy()} press={()=>maintenance(scope)}/>}
   {!inBucket()&&!hubSource()&&!state().pending&&!revoked()&&!state().moved&&!changed()&&link(s("onlyLocal"),local)}
  </Group>}
 </>;
 const reviewConflicts=()=> <Group title={s("syncConflicts")}>
  {scope.seed.browser&&!mobile?<Row first title={zh()?"请在桌面或手机应用中查看并处理冲突。":"Review and resolve conflicts in the desktop or mobile app."}/>:conflicts().map(item=><Row first title={item.name} stack={mobile}>
   {item.versions.filter(version=>!version.local).map(version=><Button height={44} variant="text" label={s("reviewVersions")} press={()=>compare(scope,item,version,refresh)}/>)}
  </Row>)}
 </Group>;
 return <View style={{gap:mobile?20:16}}>
  {!!created()&&<Group title={zh()?"已新建独立空间":"Separate space created"}>
   <View style={{padding:16,gap:10}}>
    <Label text={zh()?"请从此目录打开新空间。原空间与新空间独立保存。":"Open the new space from this folder. Both spaces remain separate."}/>
    <Label small text={created()!.targetDir}/>
    <View class="flex-row items-center flex-wrap" style={{gap:12}}>
     {link(zh()?"复制目录":"Copy folder",()=>copyText(scope.locale(),created()!.targetDir))}
    </View>
   </View>
  </Group>}
  {restart()?<Group title={s("openAgain")}>{primary(s("reopen"),reopen)}</Group>:!account()?!error()&&<Label text={s("loading")}/>:!eligible()||accessLost()&&!connection()?.revoked?
   <Group title={s("syncGuide")}><View style={{padding:16,gap:12}}>
    <Label text={s(signed()?"hubAccessRequired":"syncGuideDetail")}/>
    {primary(signed()?(zh()?"查看同步服务":"Sync service"):s("guideLogin"),props.service)}
   </View></Group>:!connection()?!error()&&<Label text={s("loading")}/>:state().legacyRelay&&state().local==="none"?caution(s("storageRetired")):mounted()?<>
    {conflictCount()>0&&reviewConflicts()}
    {status()}
    {busy()&&!transferring()&&!verifying()&&<Label text={s("syncWorking")}/>}
    {!!error()&&!transferring()&&caution(error())}
    {!!counters().validationFailed&&caution(zh()?"有内容未通过校验，请检查同步进度":"Verification failed. Review sync progress.")}
    {details()}
   </>:setup()}
  {!transferring()&&deferred()&&<>{caution(describe(deferred()!))}{link(t("workbench.cancel"),forget)}</>}
  {!transferring()&&(!!error()||connection()?.pending&&!connection()?.canRetry)&&<>
   {!!error()&&(!connection()||!mounted())&&caution(error())}
   {link(s(connection()?.unconfirmed?"modeRecheck":"refresh"),async()=>{error.set("");await refresh();})}
  </>}
 </View>;
}
