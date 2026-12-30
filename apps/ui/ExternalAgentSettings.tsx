import {View,Text,signal,type ViewRef} from "nsh";
import {assistant,activeCredentials} from "./assistant";
import {AgentInput,AgentSelect,agentDialog,controlHeight} from "./AgentControls";
import {Button} from "./ShellControls";
import {Label,Row,message,copyText,localTime,type SettingsScope} from "./SettingsControls";
import {appearanceTokens as theme} from "./native-appearance";
import type {ApprovalMode,SessionSummary} from "../../plugins/assistant/src/types";

const modes:ApprovalMode[]=["request","assisted","full-access"];
type Credential={session:SessionSummary;token:string};

export function externalAgentAvailable(seed:SettingsScope["seed"]){
 return !seed.android&&(!seed.mobile||!!seed.browser);
}
export function ExternalAgentSettings(p:{scope:SettingsScope;origin:string}){
 const scope=p.scope,t=message(scope),title=t("settings.externalAgent");
 if(!externalAgentAvailable(scope.seed))return null;
 let trigger:ViewRef;
 function open(){
  const sessions=signal<SessionSummary[]>([]),name=signal(""),mode=signal(0),issued=signal<Credential|undefined>(undefined),busy=signal(false),error=signal("");
  const labels=["settings.agentRequestApproval","settings.agentAssistedApproval","settings.agentFullAccess"].map(key=>t(key));
  const origin=p.origin.replace(/\/$/,"");
  const previous=signal<string>(),next=signal<string>();
  let generation=0,first:ViewRef;
  async function refresh(cursor?:string){
   const current=++generation;
   try{
    const page=await assistant.request<{items:SessionSummary[];previousCursor?:string;nextCursor?:string}|SessionSummary[]>("sessions.list",{window:true,external:true,cursor});
    if(generation!==current)return;
    sessions.set(activeCredentials(Array.isArray(page)?page:page.items,Date.now()/1000));
    previous.set(Array.isArray(page)?undefined:page.previousCursor);
    next.set(Array.isArray(page)?undefined:page.nextCursor);
   }catch{if(generation===current)error.set(t("settings.cannotReadAgentCredentials"));}
  }
  async function update(id?:string){
   if(busy()||!id&&!name().trim())return;
   generation++;busy.set(true);error.set("");
   try{
    if(id){
     await assistant.request("external.revoke",{id});
     if(issued()?.session.id===id)issued.set(undefined);
    }else{
     issued.set(await assistant.request<Credential>("external.issue",{title:name().trim(),mode:modes[mode()]}));
     name.set("");
    }
    assistant.changed();assistant.configurationChanged();
   }catch{error.set(t("settings.agentCredentialUnconfirmed"));}
   finally{await refresh();busy.set(false);}
  }
  void refresh();
  agentDialog("external-agent",title,520,()=> <>
   <Text style={{fontWeight:600,fontSize:16,color:theme().text}}>{title}</Text>
   <View style={{gap:4,paddingBottom:4}}>{["MCP","HTTP"].map((label,index)=><View class="flex-row" style={{gap:4}}>
    <Text style={{fontSize:13,width:44,fontWeight:600,color:theme()["text-muted"]}}>{label}</Text>
    <Text style={{fontSize:13,flex:1,fontFamily:"monospace",color:theme().text}}>{origin+(index?"/api":"/mcp")}</Text>
   </View>)}</View>
   <View class="flex-row flex-wrap" style={{alignItems:"flex-end",gap:12}}>
    <View style={{flexGrow:1,flexBasis:144}}><AgentInput scope={scope} bind={node=>first=node} label={t("settings.agentCredentialName")} value={name()} set={name.set} submit={()=>update()} disabled={busy()} limit={40}/></View>
    <View style={{flexGrow:1,flexBasis:144}}><AgentSelect scope={scope} title={t("settings.agentApprovalMode")} options={labels} selected={mode()} change={mode.set} disabled={busy()}/></View>
    <Button variant="primary" height={controlHeight(scope)} label={t("settings.issueAgentCredential")} disabled={busy()||!name().trim()} press={()=>update()}/>
   </View>
   {mode()!==2&&<Label small text={scope.locale()==="zh"?"HTTP 无法交互批准。需要人工批准时，请使用支持表单交互的 MCP 客户端。":"HTTP cannot collect approvals. For manual approval, use an MCP client with form support."}/>}
   {!!issued()&&<View class="flex-row flex-wrap" style={{gap:12,alignItems:"flex-end",justifyContent:"flex-end"}}>
    <View style={{flexGrow:1,flexBasis:192}}><AgentInput scope={scope} label={t("settings.agentCredentialOnce")} readonly value={issued()!.token}/></View>
    <Button height={controlHeight(scope)} label={t("settings.copyAccessToken")} press={()=>copyText(scope.locale(),issued()!.token)}/>
   </View>}
   {sessions().map(row=><Row inset stack>
    <View style={{gap:2,minWidth:0}}>
     <Label bold text={row.title}/>
     <Label small text={labels[modes.indexOf(row.approvalMode)]+" · "+localTime(row.expiresAt!*1000,scope.locale())}/>
    </View>
    <View style={{alignSelf:"flex-start"}}><Button alignStart variant="text" height={controlHeight(scope)} color={theme().danger} label={t("workbench.revokeAccess")} disabled={busy()} press={()=>update(row.id)}/></View>
   </Row>)}
   {(!!previous()||!!next())&&<View class="flex-row justify-between"><Button variant="text" height={controlHeight(scope)} label={scope.locale()==="zh"?"上一页":"Previous"} disabled={busy()||!previous()} press={()=>refresh(previous())}/><Button variant="text" height={controlHeight(scope)} label={scope.locale()==="zh"?"下一页":"Next"} disabled={busy()||!next()} press={()=>refresh(next())}/></View>}
   {!!error()&&<Label danger text={error()}/>}
  </>,()=>!busy(),trigger,()=>first?.focus());
 }
 return <Row bold title={title}><Button testID={title} bind={node=>trigger=node} height={controlHeight(scope)} label={t("settings.settings")} press={open}/></Row>;
}
