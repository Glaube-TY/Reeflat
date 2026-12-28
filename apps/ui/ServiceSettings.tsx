import build from "./nsh.json";
import {View,Text,signal,effect,cleanup,type ViewRef} from "nsh";
import {postUpdateText} from "./feedback-copy";
import {controlHeight} from "./AgentControls";
import {ExternalAgentSettings} from "./ExternalAgentSettings";
import {Progress} from "nsh/base";
import emojiLicense from "./generated-emoji/license.json";
import {Button,Icon,ring,confirmAction,run} from "./ShellControls";
import {appearanceTokens as theme} from "./native-appearance";
import {invoke} from "./workbench";
import {Group,Row,Label,Toggle,SettingSelect,Field,message,native,dialog,draft,guarded,copyText,type Page} from "./SettingsControls";

type API={state:string;port:number;enabled:boolean;remoteEnabled:boolean};
type Binding={port:number;url?:string;error?:string;api?:boolean};
type Status={local?:Binding;remote?:Binding};
export function validPort(value:string){return /^\d{1,5}$/.test(value)&&(+value===0||+value>=1024&&+value<=65535);}
export function secureAddress(value:string){return /^https:\/\/(?:[\w.-]+|\[[\da-f:]+\])(?::\d{1,5})?(?:\/[^\s?#]*)?$/i.test(value);}
function ServiceAddress(props:Page){
 const scope=props.scope,t=message(scope),context=scope.current().context;
 if(scope.seed.android){
  const hub=guarded<{address?:string;remoteAddress?:string}>(scope,"hub",()=>invoke("platform.sync.connection.read",{context}),{});
  return <Group title={t("sync.currentHubDevice")}>
   <Row first title={hub.value().address??t("sync.dataHubIsNotConfigured")}/>
   {!!hub.value().remoteAddress&&<Row title={t("settings.serviceRemoteAddress")} detail={hub.value().remoteAddress}/>}
   {hub.feedback()}
  </Group>;
 }
 const remote=guarded<string>(scope,"remote",()=>invoke("platform.local-api.remote-address.read",{context}),"");
 const address=signal<string|null>(null),dirty=()=>address()!==null&&address()!==remote.value();
 draft(scope,"network",dirty);
 const save=async()=>{
  const next=address()?.trim();
  if(next===undefined||next&&!secureAddress(next))return;
  await remote.write(()=>invoke("platform.local-api.remote-address.write",{context,expected:remote.value(),address:next}));
  if(!remote.disabled())address.set(null);
 };
 return <Group title={t("settings.serviceAddress")}>
 <Row first title={t("settings.servicePort")}><Label text={scope.seed.port??"—"}/></Row>
 <Row title={t("settings.dockerServiceAddress")}><Label text={scope.seed.origin??"—"}/></Row>
 <Row title={t("settings.serviceRemoteAddress")}><View style={{width:210,gap:6}}>
 <Field stretch autoCorrect={false} height={controlHeight(scope)} label={t("settings.serviceRemoteAddress")} placeholder="https://example.com" limit={512} disabled={remote.disabled()} value={address()??remote.value()} set={address.set} submit={save}/>
 {dirty()&&<Button height={controlHeight(scope)} label={scope.locale()==="zh"?"保存":"Save"} disabled={remote.disabled()||!!address()&&!secureAddress(address()!)} press={save}/>}
 </View></Row>
 {remote.feedback()}
 <Row title={t("settings.apiDocumentation")}><Button height={controlHeight(scope)} variant="text" label={t("settings.openApiDocs")} trailingIcon="reeflat-external-link" press={()=>native("api.docs")}/></Row>
 {!!scope.seed.origin&&<ExternalAgentSettings scope={scope} origin={scope.seed.origin!}/>}
 </Group>;
}
export function Network(props:Page){
 const scope=props.scope;
 const t=message(scope),zh=()=>scope.locale()==="zh",context=scope.current().context;
 if(scope.seed.mobile||scope.seed.browser)return <ServiceAddress scope={scope}/>;
 const bindings=signal<Status>({}),port=signal<string|null>(null),address=signal<string|null>(null);
 let portInput:ViewRef,addressInput:ViewRef,alive=true;
 const api=guarded<API>(scope,"service",()=>invoke("platform.local-api.read"),{state:"",port:53880,enabled:false,remoteEnabled:false});
 const remote=guarded<string>(scope,"remote",()=>invoke("platform.local-api.remote-address.read",{context}),"");
 const readStatus=async()=>{
  if(scope.active()!=="network")return;
  const reply=await native<Status>("network.status").catch(()=>({}));
  if(alive)bindings.set(reply);
 };
 effect(()=>{
  if(scope.active()!=="network")return;
  const timer=setInterval(()=>void readStatus(),1000);
  queueMicrotask(()=>void readStatus());cleanup(()=>clearInterval(timer));
 });
 cleanup(()=>{alive=false;});
 draft(scope,"network",()=>port()!==null&&port()!==String(api.value().port)||address()!==null&&address()!==remote.value());
 async function configure(patch:Partial<API>&{rotate?:boolean}){
  const previous=api.value();
  bindings.set({});
  await api.write(()=>invoke("platform.local-api.configure",{state:previous.state,enabled:previous.enabled,remoteEnabled:previous.remoteEnabled,rotate:false,port:previous.port,...patch}));
  if(!api.disabled()&&patch.port!==undefined)port.set(null);
  await readStatus();
 }
 const origin=(key:keyof Status)=>bindings()[key]?.port===api.value().port?bindings()[key]?.url:undefined;
 const local=()=>api.value().enabled?origin("local"):undefined;
 const error=(key:keyof Status)=>bindings()[key]?.error?(zh()?"无法监听，请检查端口和网络":"Check port and network"):"…";
 const portError=()=>port()!==null&&!validPort(port()!)?(zh()?"端口为 1024–65535，0 恢复默认":"Use 1024–65535 or 0 for default"):"";
 const addressError=()=>address()&&!secureAddress(address()!)?(zh()?"请输入 HTTPS 地址":"Enter an HTTPS address"):"";
 const save=()=>zh()?"保存":"Save";
 const commitPort=()=>port()===null?undefined:portError()?portInput.focus():configure({port:Number(port())});
 async function commitAddress(){
  if(address()===null)return;
  if(addressError()){addressInput.focus();return;}
  await remote.write(()=>invoke("platform.local-api.remote-address.write",{context,expected:remote.value(),address:address()}));
  if(!remote.disabled())address.set(null);
 }
 return <>
  <Group title={t("settings.serviceAddress")}>
   <Row first error={portError()} title={t("settings.servicePort")}><View class="flex-row items-center" style={{gap:8,width:port()===null?108:220}}>
    <Field stretch autoCorrect={false} label={t("settings.servicePort")} invalid={!!portError()} limit={5} bind={node=>portInput=node} value={port()??String(api.value().port)} set={port.set} disabled={api.disabled()} submit={commitPort}/>
    {port()!==null&&<Button label={save()} disabled={api.disabled()} press={commitPort}/>}
   </View></Row>
   {!!origin("remote")&&<Row title={zh()?"局域网地址":"LAN address"} detail={origin("remote")}/>}
   <Row title={t("settings.serviceRemoteAddress")}><View class="flex-row items-center" style={{gap:8,flexShrink:1,width:465}}>
    <Field stretch autoCorrect={false} label={t("settings.serviceRemoteAddress")} placeholder="https://example.com" limit={512} bind={node=>addressInput=node} value={address()??remote.value()} set={address.set} error={addressError()} disabled={remote.disabled()} submit={commitAddress}/>
    {address()!==null&&<Button label={save()} disabled={remote.disabled()} press={commitAddress}/>}
   </View></Row>{remote.feedback()}
  </Group>
  <Group title={zh()?"HTTP / MCP 服务":"HTTP / MCP service"}>
   <Toggle first title={t("settings.allowApplicationsOnThisDevice")} badge={api.value().enabled?undefined:t("settings.off")} detail={api.value().enabled?local()??error("local"):undefined} disabled={api.disabled()} checked={api.value().enabled} change={enabled=>configure({enabled})}/>
   <Toggle title={t("settings.remoteAgentAccess")} checked={api.value().remoteEnabled} disabled={api.disabled()} change={remoteEnabled=>configure({remoteEnabled})} detail={api.value().remoteEnabled?(bindings().remote?.api?origin("remote"):undefined)??error("remote"):undefined}/>
   {["/mcp","/api/broker"].map(path=><>{!!local()&&<Row title={path==="/mcp"?"MCP":"HTTP"} detail={local()+path}><Button label={zh()?"复制地址":"Copy address"} press={()=>copyText(scope.locale(),local()+path)}/></Row>}</>)}
   {(api.value().enabled||api.value().remoteEnabled)&&<Row title={zh()?"访问令牌":"Access token"}>
    <Button variant="text" label={zh()?"复制令牌":"Copy token"} press={()=>native("clipboard.copyLocalToken")}/>
    <Button label={t("settings.rotateAccessToken")} disabled={api.disabled()} press={()=>confirmAction(scope.locale(),zh()?"更换后，旧令牌立即失效。":"The current token will stop working.",t("settings.rotateAccessToken"),()=>configure({rotate:true}))}/>
   </Row>}
   <Row title={zh()?"API 文档":"API documentation"}><Button variant="text" trailingIcon="reeflat-external-link" size={14} label={zh()?"打开 API 文档":"Open API documentation"} disabled={!local()} press={()=>native("api.docs")}/></Row>
   {!!local()&&<ExternalAgentSettings scope={scope} origin={local()!}/>}
   {api.feedback()}
  </Group>
 </>;
}

type Reply<T>={ok:boolean;result:T;code?:string};
type Preferences={state:string;frequency:string;channel:string;skippedVersion:string};
type UpdateNotice={outcome:string;targetVersion:string;fromVersion?:string};
let dismissedUpdateNotice="";
const noticeIdentity=(notice:UpdateNotice)=>JSON.stringify([notice.fromVersion??"",notice.targetVersion,notice.outcome]);
type Update={phase:string;edition:string;channel:string;taskId:string;preferences:Preferences;snapshotProtection?:string;code?:string;diagnostic?:{stage?:string};offer?:{version:string;notes:string;installable:boolean};progress?:{receivedBytes:number;totalBytes:number};postUpdate?:UpdateNotice};
type Info={version:string;arch:string;system:string;licenses:[string,string][]};
async function request<T>(channel:string,input:object={}){
 const reply=await native<Reply<T>>(channel,input);
 if(!reply.ok)throw Error(reply.code);
 return reply.result;
}
export function About(props:Page){
 const scope=props.scope;
 const t=message(scope),zh=()=>scope.locale()==="zh",info=signal<Info|null>(null),update=signal<Update|null>(null),busy=signal(false);
 const desktop=scope.seed.desktop||scope.seed.android;
 const frequencies=["startup","daily","weekly","manual"];
 const result=(value:Update)=>{update.set(value.postUpdate&&noticeIdentity(value.postUpdate)===dismissedUpdateNotice?{...value,postUpdate:undefined}:value);scope.update(value.phase==="available"||value.phase==="ready");};
 const refresh=async()=>result(await request<Update>("update.snapshot"));
 if(desktop){
  void native<Info>("application.info").then(info.set).catch(()=>{});
  effect(()=>{
   if(scope.active()!=="about")return;
   void refresh().catch(()=>{});
   const timer=setInterval(()=>{if(busy()||update()?.phase==="downloading")void refresh().catch(()=>{});},350);
   cleanup(()=>clearInterval(timer));
  });
 }
 async function action(name:string,input:object={}){
  if(busy()&&name!=="cancel")return;
  busy.set(true);
  try{result(await request<Update>("update."+name,input));}
  finally{busy.set(false);}
 }
 function dismissNotice(){
  const current=update();if(!current?.postUpdate)return;
  dismissedUpdateNotice=noticeIdentity(current.postUpdate);result(current);
 }
 const prefs=()=>update()?.preferences;
 const configure=(patch:Partial<Preferences>)=>{
  const {state,channel,frequency,skippedVersion}=prefs()!;
  return action("configure",{state,channel,frequency,skippedVersion,...patch});
 };
 const switchChannel=(index:number)=>index?confirmAction(scope.locale(),zh()?"预览版本可能不稳定。":"Preview builds may be unstable.",zh()?"切换到预览版":"Switch to preview",()=>configure({channel:"preview",skippedVersion:""})):configure({channel:"stable",skippedVersion:""});
 const offer=()=>update()?.offer;
 const downloading=()=>update()?.phase==="downloading";
 const ready=()=>update()?.phase==="ready";
 let licensesButton:ViewRef,diagnosticsButton:ViewRef;
 async function licenses(){
let rows=info()?.licenses;
if(scope.seed.browser){
try{rows=await native<Info["licenses"]>("application.licenses");}catch{rows=[];}
}
rows=[...(rows??[]),["Fluent Emoji · Emojibase",emojiLicense]];
dialog(scope,"licenses",t("settings.licenses"),680,()=> <>{rows?.length?rows.map(([name,text])=><View><Label bold text={name}/><Label small text={text}/></View>):<Label text={t("settings.licensesUnavailable")}/>}</>,undefined,undefined,licensesButton);
}
async function diagnostics(){
if(scope.seed.browser){
const summary=await native<{system?:string;runtime?:string}>("application.diagnostics");
return [[t("settings.diagnosticPlatform"),"NAS Docker"],[t("settings.softwareVersion"),build.version],[t("settings.systemVersion"),summary.system],[t("settings.browserRuntime"),summary.runtime],[t("workbench.language"),scope.appearance.preference()+" / "+scope.locale()]].filter(row=>row[1]).map(row=>row.join(" — ")).join("\n")+"\n"+(zh()?"更新前备份持久卷，再按镜像摘要重建。":"Back up the volume before replacing the image by digest.");
}
  const summary=await request<{version:string;edition:string;system:string}>("application.diagnostics");
  const edition=summary.edition==="development"?"Development":summary.edition==="portable"?"Portable":"Installed";
  const report=[[t("settings.diagnosticPlatform"),scope.seed.android?"Android":"Windows"],[t("settings.softwareVersion"),summary.version],[t("settings.hostEdition"),t("settings.edition"+edition)],[t("settings.systemVersion"),summary.system],[t("workbench.language"),scope.appearance.preference()+" / "+scope.locale()]].map(row=>row.join(" — ")).join("\n");
  const journal=await request<{text:string}>("update.logs").then(value=>value.text).catch(()=>t("settings.diagnosticsUnavailable"));
  const advice=zh()?"更新失败时保留数据，重新检查更新。":"Keep your files and check for updates again.";
  const status=update(),code=status?.code??"",stage=status?.diagnostic?.stage??"";
  const failure=["update_unavailable","update_download_failed","update_drain_timeout","update_shutdown_failed","update_snapshot_failed","upgrade_required"].includes(code)?(["response","trust"].includes(stage)?stage+" / ":"")+code:"";
  return [report,protection(),failure,advice,journal?t("settings.updateLog")+"\n"+journal:""].filter(Boolean).join("\n");
 }
 const protection=()=>update()?.snapshotProtection==="pending"?(zh()?"已验证启动。新快照完成后释放更新前快照。":"Startup verified. Keeping the prior snapshot until a new one is ready."):update()?.snapshotProtection==="protected"?(zh()?"已保留更新前快照。":"Pre-update snapshot retained."):"";
 const heading=(title:string)=><View style={{gap:12,paddingTop:20,borderTopWidth:1,borderColor:theme()["border-soft"]}}><Label bold text={title}/></View>;
 return <View style={{maxWidth:532,width:"100%",alignSelf:"center",gap:12}}>
  <View class="flex-row items-center" style={{gap:12}}><Icon name="reeflat-logo" size={36} builtin/><View style={{gap:4}}>
   <Text style={{fontWeight:600,fontSize:20,color:theme().text}}>Reeflat</Text>
  <Label small text={t("settings.aboutDescription")}/></View></View>
  {!!info()&&<View class="flex-row"><Button variant="text" color={theme()["text-secondary"]} label={t("settings.softwareVersion")+" "+info()!.version} press={()=>dialog(scope,"build-info",t("settings.softwareVersion"),420,()=> <Label text={[info()?.version,info()?.system,info()?.arch,update()?.edition].join(" · ")}/>)}/></View>}
  {!!update()?.postUpdate&&<View style={{gap:8}}><Label text={postUpdateText(scope.locale(),update()!.postUpdate!)}/><Button variant="text" label={t("settings.dismissBoot")} press={dismissNotice}/></View>}
  {!!prefs()&&<>
   <View class="flex-row flex-wrap" style={{gap:16}}>
   <SettingSelect stacked title={t("settings.updateFrequency")} locale={scope.locale()} selected={frequencies.indexOf(prefs()!.frequency)} options={["Startup","Daily","Weekly","Manual"].map(value=>t("settings.update"+value))} change={index=>configure({frequency:frequencies[index]})} disabled={busy()}/>
   <SettingSelect stacked title={t("settings.updateChannel")} locale={scope.locale()} selected={Number(prefs()?.channel==="preview")} options={zh()?["稳定版","预览版"]:["Stable","Preview"]} change={switchChannel} disabled={busy()}/>
   </View>
   {!scope.seed.android&&update()?.edition!=="installed"&&<Label small text={t(update()?.edition==="portable"?"settings.updatePortable":"settings.updateDevelopment")}/>}
   <View class="flex-row items-center" style={{gap:8}}>
    <Button variant="primary" height={44} label={t("settings.checkUpdates")} disabled={busy()} press={()=>action("check")}/>
    {!!offer()&&<><Label text={offer()!.version}/><Button disabled={busy()} variant="text" label={t(prefs()?.skippedVersion===offer()?.version?"settings.updateUnskip":"settings.updateSkip")} press={()=>configure({skippedVersion:prefs()?.skippedVersion===offer()?.version?"":offer()!.version})}/></>}
    {offer()?.installable&&<Button label={downloading()?t("settings.cancelDownload"):ready()?(zh()?"安装":"Install"):(zh()?"下载":"Download")} press={()=>action(downloading()?"cancel":ready()?"install":"download",{channel:update()?.channel,taskId:update()?.taskId,version:offer()?.version})}/>}
   </View>
   {["unavailable","failed"].includes(update()?.phase??"")&&<Label danger text={zh()?"无法检查更新":"Update unavailable"}/>}
   {update()?.phase==="current"&&<Label text={zh()?"已是最新版本":"Up to date"}/>}
   {update()?.phase==="ahead"&&<Label text={zh()?"当前版本较新，等待稳定版追平。":"Your version is newer. Waiting for the stable channel to catch up."}/>}
   {!!protection()&&<Label small text={protection()}/>}
   {!!offer()?.notes&&<Label small text={offer()!.notes}/>}
   {!!update()?.progress&&<><Progress value={update()!.progress!.receivedBytes/Math.max(1,update()!.progress!.totalBytes)}/><Label small text={update()!.progress!.receivedBytes+" / "+update()!.progress!.totalBytes+" B"}/></>}
  </>}
   {!desktop&&<Label small text={t("settings.updateNAS")}/>}
  {heading(t("settings.aboutResources"))}
  <View>
   {["releases","repository","issues"].map((key,index)=><View role="button" focusable disabled={!desktop&&!scope.seed.browser} focusVisibleStyle={ring()} onPress={()=>run(()=>native("application.link",{key}))} class="flex-row items-center justify-between" style={{height:44,paddingHorizontal:10,borderBottomWidth:1,borderColor:theme()["border-soft"]}}>
    <Label text={t(["settings.releasePage","settings.projectRepository","settings.issueTracker"][index])}/><Icon name="reeflat-external-link" size={16}/>
   </View>)}
   <View role="button" focusable accessibilityLabel={t("settings.licenses")} ref={node=>licensesButton=node} disabled={!info()&&!scope.seed.browser} focusVisibleStyle={ring()} class="flex-row items-center justify-between" style={{height:44,paddingHorizontal:10}} onPress={()=>run(licenses)}><Label text={t("settings.licenses")}/><Icon name="reeflat-chevron-right" size={16}/></View>
  </View>
  {(desktop||scope.seed.browser)&&<>
   {heading(t("settings.aboutSupport"))}
   <View class="flex-row flex-wrap" style={{gap:8}}>
    <Button label={t("settings.copyDiagnostics")} press={async()=>copyText(scope.locale(),await diagnostics())}/>
    <Button label={t("settings.previewDiagnostics")} bind={node=>diagnosticsButton=node} press={async()=>{const report=await diagnostics();dialog(scope,"diagnostics",t("settings.previewDiagnostics"),480,()=> <><Text style={{fontFamily:"monospace",fontSize:13,lineHeight:20,color:theme().text}}>{report}</Text><View class="flex-row justify-end" style={{gap:8}}><Button label={t("settings.copyDiagnostics")} press={()=>copyText(scope.locale(),report)}/>{desktop&&<Button label={t("settings.exportDiagnostics")} press={()=>native("application.save",{kind:"diagnostics",content:report})}/>}</View></>,undefined,undefined,diagnosticsButton);}}/>
    {desktop&&<Button label={t("settings.exportDiagnostics")} press={async()=>native("application.save",{kind:"diagnostics",content:await diagnostics()})}/>}
    {scope.seed.desktop&&<Button variant="text" label={zh()?"打开日志目录":"Open logs"} press={()=>native("application.open-logs")}/>}
   </View>
  </>}
 </View>;
}
