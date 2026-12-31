import {AlertDialog} from "nsh/base";
import {activeRequest,showForm,closeForm,requestOpen,pendingForm,type FormRequest} from "./FormRequests";
import {Text,View,Scroll,safeAreaInsets,keyboardFrame,signal,cleanup,effect,computed,host,windowSize} from "nsh";
import {appearanceTokens as theme} from "./native-appearance";
import {Button,Icon} from "./ShellControls";
import {SettingSwitch} from "./SettingsControls";
import {Input,Select} from "./FormControls";
import {DialogSession,DialogError,type DialogCall,type Inputs,type Prompt} from "./dialog-session";
import {protectedDraft} from "./dialog-draft";
import {Editor} from "./markdown/Editor";
import {invoke} from "./workbench";
import {clockLabel} from "./Notifications";
import {translate,type Language} from "./language";
type Progress={prepareClose?:(save:()=>Promise<boolean>)=>void;submitting:()=>void;closed:(ok:boolean,confirmed?:boolean)=>void};
export function dialogMode(prompt:Prompt|undefined,touch:boolean,width:number){
 if(!prompt||prompt.kind==="alert"||prompt.kind==="confirm")return "center";
 const fields=prompt.fields??[];
 if(prompt.kind==="editor"||prompt.kind==="markdown"||fields.length>1||fields[0]?.kind==="markdown")return "page";
 return touch||width<600||fields[0]?.kind==="choice"||fields[0]?.kind==="toggle"?"sheet":"center";
}
export function presentDialog(key:string,call:DialogCall,locale:Language,returnFocus?:()=>void,titlebar=0,progress?:Progress,touch=false){
 let release=()=>false as boolean|Promise<boolean>;
 const ready=signal(false);
 let session:DialogSession|undefined,failure:unknown;
 const outcome=signal<{ok:boolean;confirmed:boolean}>();
 function content(){
  effect(()=>{if(outcome()&&activeRequest()===request)void closeForm(request);});
  return <Dialog session={session} failure={failure} touch={touch} locale={locale} titlebar={titlebar} prepareClose={progress?.prepareClose}
   submitting={progress?.submitting} close={async(ok,confirmed)=>{outcome.set({ok,confirmed});}} protect={next=>{release=next;}}/>;
 }
 const request:FormRequest={key,titlebar,returnFocus,ready,content,
  beforeClose:()=>!session||outcome()?true:release(),
  closed:()=>progress?.closed(outcome()?.ok??false,outcome()?.confirmed??false)};
 if(requestOpen(key))return;
 showForm(request);
 void DialogSession.open(call).then(value=>{
  session=value;
  if(dialogMode(value.metadata.prompt,touch,windowSize().width)==="sheet")request.sheet="bottom";
 },cause=>{failure=cause;}).finally(()=>ready.set(true));
}
export function presentViewDialog(view:{surfaceId:string;mount?:string;dialogRequestId?:string},locale:Language,returnFocus?:()=>void,titlebar=0,progress?:Progress){
 const requestId=view.dialogRequestId;if(!requestId)return;
 const surfaceId=view.surfaceId,key="protected-dialog-"+requestId;
 if(pendingForm("protected-dialog-"))return;
 presentDialog(key,async(action,input={})=>{
  const packet={format:1,id:"protected-dialog",operationId:"platform.dialogs."+action,input:{...input,surfaceId,requestId}};
  return JSON.parse(await host.call<string>("command",JSON.stringify(packet)));
 },locale,returnFocus,titlebar,progress,view.mount==="mobilePrimary");
}
export function localDate(value:string){if(!value)return "";const date=new Date(value);return Number.isFinite(+date)?new Date(+date-date.getTimezoneOffset()*60000).toISOString().slice(0,-1):"";}
export function utcDate(value:string){
 if(!value)return "";
 const parts=/^(\d{4}-\d\d-\d\dT\d\d:\d\d)(:\d\d)?(?:\.(\d{1,3}))?$/.exec(value);
 if(!parts||parts[3]&&!parts[2])return null;
 const full=parts[1]+(parts[2]??":00")+"."+(parts[3]??"").padEnd(3,"0");
 const instant=new Date(full);
 return Number.isFinite(+instant)&&localDate(instant.toISOString())===full?instant.toISOString():null;
}
type Reminder=import("./dialog-session").DialogReminder;
type Conflicts={count:number;items:{payload:{title:Record<Language,string>}}[]};
export function previewReminder(fireAt:string,reminder:Reminder,show:(result:Conflicts)=>void,request=invoke){
 let active=true;
 const timer=setTimeout(()=>{
  void request<Conflicts>("platform.notifications.conflicts",{fireAt,excludeProvider:reminder.provider,excludeNotificationId:reminder.notificationId})
   .then(result=>{if(active)show(result);}).catch(()=>{});
 },160);
 return ()=>{active=false;clearTimeout(timer);};
}
function ReminderPreview(p:{fireAt:string;locale:Language;reminder:Reminder;registered:boolean}){
 const conflict=signal<Conflicts|undefined>(undefined);
 const time=computed(()=>p.fireAt);
 effect(()=>{
  const value=time();
  conflict.set(undefined);
  if(value&&Number.isFinite(Date.parse(value)))cleanup(previewReminder(value,p.reminder,conflict.set));
 });
 const hint=(message:string)=><Text role="status" style={{fontSize:parseFloat(theme()["type-size-small"]),lineHeight:18,color:theme()["text-muted"]}}>{message}</Text>;
 return <>
  {!!time()&&p.registered&&hint(translate(p.locale,"workbench.notificationRegistered",[clockLabel(p.locale,Date.parse(time()))]))}
  {!!conflict()?.count&&hint(translate(p.locale,"workbench.notificationCollision",[conflict()!.count,conflict()!.items[0]?.payload.title[p.locale]??""]))}
 </>;
}
export function Dialog(props:{session?:DialogSession;failure?:unknown;touch:boolean;locale:Language;titlebar?:number;prepareClose?:Progress["prepareClose"];submitting?:()=>void;close:(ok:boolean,confirmed:boolean)=>Promise<void>;protect:(request:()=>boolean|Promise<boolean>)=>void}){
 const session=signal<DialogSession|undefined>(undefined),input=signal<Inputs>({text:"",values:{}}),busy=signal(false),completed=signal(false),fault=signal(""),error=signal("");

 const dates=signal<Record<string,string>>({}),safe=safeAreaInsets();
 const invalid=()=>Object.values(dates()).some(value=>utcDate(value)===null);
 const mode=dialogMode(props.session?.metadata.prompt,props.touch,windowSize().width);
 const sheet=()=>mode==="sheet",page=()=>mode==="page";
 const full=()=>page()&&(windowSize().width<800||windowSize().height<520);
 const available=()=>Math.max(0,windowSize().height-Math.max(props.titlebar??0,safe().top)-Math.max(safe().bottom,keyboardFrame().height));
 const height=()=>full()?available():sheet()?Math.min(available(),560):Math.min(page()?680:Infinity,Math.max(0,available()-48));
 const width=()=>full()?windowSize().width:Math.min(page()?760:parseFloat(theme()["dialog-width"]),windowSize().width-(sheet()?0:48));
 let ack:Promise<void>|undefined,success=false,acceptedChoice=false;
 let mounted=true,choosing=false,composing=false,saving:ReturnType<typeof protectedDraft>|undefined,timer:ReturnType<typeof setTimeout>|undefined;
 const t=(key:string)=>translate(props.locale,"workbench."+key);
 const message=(code:string)=>t(code==="body_too_large"?"theInputIsTooLongShortenItAnd":code==="invalid_argument"?"checkTheInput":code==="conflict"?"theInputVersionChangedYourInputIsKept":"theOutcomeIsUnconfirmedYourInputIsKept");
 function fail(cause:unknown){if(!mounted)return;const code=cause instanceof DialogError?cause.code:"unknown";if(code!=="invalid_argument"&&code!=="body_too_large")fault.set(code);error.set(code);}
 function acknowledge(active:DialogSession){
  return ack??=active.ack().then(async()=>{if(mounted)await props.close(success,acceptedChoice);}).catch(cause=>{ack=undefined;throw cause;});
 }
 async function check(active:DialogSession){
  if(!mounted)return;try{const next=await active.status();if(!mounted)return;
   if(next?.completed){success=!next.code;completed.set(true);if(next.code){fault.set(next.code);error.set(next.code);}else{await acknowledge(active);return;}}
   else if(next&&next.phase!=="waiting"){busy.set(true);if(next.phase==="submitting")props.submitting?.();}
  }catch(cause){fail(cause);}if(mounted&&!completed())timer=setTimeout(()=>void check(active),300);
 }
 if(props.session){
  const value=props.session;
  saving=protectedDraft(value,fail);
  session.set(value);input.set(value.saved);busy.set(value.metadata.phase!=="waiting");
  timer=setTimeout(()=>void check(value),300);
 }else fail(props.failure);
 cleanup(()=>{mounted=false;saving?.dispose();if(timer!==undefined)clearTimeout(timer);});
 function change(next:Inputs){if(!saving||!session()||busy()||fault())return;input.set(next);error.set("");if(!composing)saving.change(next);}
 async function choose(confirmed:boolean){
  if(confirmed&&invalid()||composing||choosing||busy()&&!completed()&&!fault())return false;
  const active=session();choosing=true;let accepted=false;
  try{if(!active||fault()&&!completed()){await props.close(false,false);return false;}
   if(completed()){void acknowledge(active).catch(fail);return false;}
   busy.set(true);acceptedChoice=confirmed;await saving!.choose(confirmed);accepted=true;return false;
  }catch(cause){fail(cause);return false;}finally{choosing=false;if(!accepted&&mounted){acceptedChoice=false;busy.set(false);}}
 }
 props.prepareClose?.(async()=>{
  if(!mounted||!saving||composing||choosing||busy()||fault()||completed())return false;
  try{await saving.persist();}catch(cause){fail(cause);return false;}
  return mounted&&!composing&&!choosing&&!busy()&&!fault()&&!completed();
 });
 props.protect(()=>choose(false));
 const prompt=()=>session()?.metadata.prompt;
 const locked=()=>!!session()?.metadata.readOnly||busy()||completed()||!!fault();
 const setField=(key:string,value:string|boolean)=>change({...input(),values:{...input().values,[key]:value}});
 const composingNow=(value:boolean)=>{composing=value;if(!value&&!busy()&&!fault())saving?.change(input());};
 const editor=(label:string,source:()=>string,send:(value:string)=>void,profile:Prompt["editorProfile"],options:Prompt["editorOptions"])=><Editor label={label} locale={props.locale} source={source()} onChange={send} onCompositionChange={composingNow} profile={profile??"compact"} options={options} readOnly={locked()||prompt()?.kind==="markdown"}/>;
 const button=(label:string,confirm:boolean,disabled=false)=><Button label={label} variant={confirm?"primary":undefined} disabled={disabled} height={props.touch||sheet()?48:40} press={()=>choose(confirm)}/>;
 const radius=()=>full()?0:parseFloat(theme()[sheet()?"mobile-sheet-radius":"dialog-radius"]);
 const title=()=>prompt()?.title[props.locale]??t("opening");
 const ok=()=>button(t("ok"),true,!session()||busy()||invalid());
 const decision=prompt();
 if(decision?.kind==="confirm"||decision?.kind==="alert"){
  if(!busy())void AlertDialog.show({title:title(),description:decision.message?.[props.locale],actions:[
   ...decision.kind==="confirm"?[{id:"cancel",role:"cancel" as const,label:t("cancel")}]:[],
   {id:"accept",label:t("ok")}
  ]}).then(result=>{if(mounted)return choose(result.action==="accept");}).catch(fail);
  return <>{!!error()&&<View style={{maxWidth:width(),backgroundColor:theme()["dialog-bg"],padding:16,borderRadius:radius(),gap:12}}>
   <Text role="alert" style={{color:theme().danger}}>{message(error())}</Text>
   {button(t("closeAndKeepInput"),false,false)}
  </View>}</>;
 }
 return <View testID="protected-surface" style={{width:width(),maxHeight:height(),height:page()?height():undefined,borderWidth:full()?0:1,borderColor:theme().border,borderRadius:sheet()?0:radius(),borderTopLeftRadius:radius(),borderTopRightRadius:radius(),borderCurve:"continuous",backgroundColor:theme()["dialog-bg"],paddingHorizontal:full()||sheet()?Math.max(16,safe().left,safe().right):24,paddingVertical:full()?8:16,gap:12}} accessibilityLabel={title()}>
  <View class="flex-row items-center" style={{gap:8}}>
   {page()&&<Button label={t("mobileBack")} icon="reeflat-chevron-left" variant="icon" width={48} height={48} disabled={busy()||!!fault()} press={()=>choose(false)}/>}
   <Text style={{flex:1,fontWeight:600,fontSize:parseFloat(theme()[page()?"type-size-heading":"type-size-title"]),numberOfLines:2,textOverflow:"ellipsis",color:theme().text}}>{title()}</Text>
   {page()&&!fault()&&ok()}
  </View>
  <Scroll smoothWheel style={{flexShrink:1}}><View style={{gap:10,paddingVertical:6}}>
  {prompt()?.message&&<Text style={{color:theme()["text-secondary"]}}>{prompt()?.message?.[props.locale]}</Text>}
  {prompt()?.kind==="editor"&&prompt()?.documentTitle!==undefined&&<Input accessibilityLabel={t("title")} onCompositionChange={event=>composingNow(event.composing)} readonly={locked()} maxLength={512} value={String(input().values.title??prompt()?.documentTitle??"")} onChange={event=>setField("title",event.value)}/>}
  {(prompt()?.kind==="editor"||prompt()?.kind==="markdown")&&<View style={{height:Math.max(180,height()-(prompt()?.documentTitle===undefined?96:152))}}>{editor(t("markdownContent"),()=>input().text,value=>change({...input(),text:value}),prompt()?.editorProfile,prompt()?.editorOptions)}</View>}
  {prompt()?.fields?.map(field=><View
   class={field.kind==="toggle"?"flex-row items-center justify-between":""} style={{gap:6,minHeight:field.kind==="toggle"?36:undefined}}><Text style={{flexShrink:1,color:theme().text}}>{field.label[props.locale]}</Text>
  {field.kind==="markdown"?editor(field.label[props.locale],()=>String(input().values[field.key]??""),value=>setField(field.key,value),field.editorProfile,field.editorOptions):
   field.kind==="toggle"?<SettingSwitch touch={props.touch} title={field.label[props.locale]} disabled={locked()} checked={input().values[field.key]===true} change={checked=>setField(field.key,checked)}/>:
   field.kind==="choice"?<Select accessibilityLabel={field.label[props.locale]} style={{height:props.touch||sheet()?48:40}}
    trigger={<View class="flex-row items-center" style={{paddingHorizontal:12,minHeight:props.touch||sheet()?48:40}}><Text style={{flex:1,color:theme().text}}>{field.choices?.find(choice=>choice.key===input().values[field.key])?.label[props.locale]??field.label[props.locale]}</Text><Icon name="reeflat-chevron-down" size={14} color={theme()["text-secondary"]}/></View>}
    disabled={locked()} value={String(input().values[field.key]??"")} items={field.choices?.map(choice=>({value:choice.key,title:choice.label[props.locale]}))} onChange={event=>{if(event.value!==null)setField(field.key,event.value);}}/>:
   <Input style={{height:props.touch||sheet()?48:40}} readonly={locked()} accessibilityLabel={field.label[props.locale]} maxLength={field.kind==="number"?32:512} value={field.kind==="dateTime"?dates()[field.key]??localDate(String(input().values[field.key]??"")):String(input().values[field.key]??"")} onCompositionChange={event=>composingNow(event.composing)} onChange={event=>{if(field.kind==="dateTime")dates.set({...dates(),[field.key]:event.value});const value=field.kind==="dateTime"?utcDate(event.value):event.value;if(value!==null)setField(field.key,value);}}/>}
  {field.kind==="dateTime"&&field.reminder&&<ReminderPreview locale={props.locale} reminder={field.reminder}
   registered={field.reminder.registered&&field.initial===input().values[field.key]}
   fireAt={input().values[field.reminder.enabledBy]!==true||busy()||completed()?"":dates()[field.key]===undefined?String(input().values[field.key]??""):utcDate(dates()[field.key])??""}/>}
  {field.kind==="dateTime"&&utcDate(dates()[field.key]??"")===null&&<Text role="alert" style={{color:theme().danger}}>{message("invalid_argument")}</Text>}
  </View>)}
  {!!error()&&<Text role="alert" style={{color:theme().danger}}>{message(error())}</Text>}
  </View></Scroll>
  {(!page()||!!fault())&&<View class="flex-row justify-end" style={{paddingTop:12,borderTopWidth:1,borderColor:theme()["border-soft"],gap:8}}>{!!fault()||!session()?button(t("closeAndKeepInput"),false,false):<>{button(t("cancel"),false,busy())}{ok()}</>}</View>}
 </View>;
}
