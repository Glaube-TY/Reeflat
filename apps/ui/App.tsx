import { cleanup, host, mount, signal, Text, View } from "nsh";
import {LayerHost} from "./LayerHost";
import {FeedbackHost,feedback} from "./Notifications";
import {appearanceTokens as tokens,attachAppearance,hostAppearanceStore} from "./native-appearance";
import {listThemes} from "./theme-resources";
import type {ThemePackage} from "./appearance";
import {Desktop} from "./Desktop";
import {DataSpacePicker,Titlebar,serviceRecovery,type HostSeed} from "./Startup";
import {Button} from "./ShellControls";
import {readWorkbench,readPlugins,transact,allocate,invoke as command,type Workbench,type Plugin} from "./workbench";

type Reminder = {jobId:string, status:string, fireAt:number, payload:{title:{zh:string,en:string}}};

function StartupScreen() {
  const state = signal("");
  const seed=signal<HostSeed>({safe:true});
  const session=signal<{current:Workbench;plugins:Plugin[]}|null>(null);
  const unread=signal(0);
  const packages=signal<ThemePackage[]>([]);
  const appearance=attachAppearance({
    source:()=>seed().systemLanguage??"system",
    safe:()=>seed().safe!==false,
    locales:()=>[seed().systemLanguage??"zh"],
    packages,
    store:hostAppearanceStore(seed,async globalThemeKey=>{
      const current=await readWorkbench();
      const preferences={...current.preferences,id:current.preferences.id??await allocate(),globalThemeKey};
      await transact(current,"preferences",{preferences},await allocate());
      packages.set(await listThemes());
    }),
  });
  const language=appearance.language;
  const notices = new Map<string,number>();
  const seen = new Set<string>();
  const started = Date.now();
  let active = true;
  let initial = true;
  async function signalReady(){
    const {instance,attempt}=await command<{instance:string;attempt:string}>("platform.safety.read");
    if(!active||!instance||!attempt)return;
    const beat=(stage:string)=>command<{starting:boolean;activating:boolean}>("platform.safety.heartbeat",{instance,attempt,stage});
    await beat("shell");
    async function pulse(){
      if(!active)return;
      const result=await beat("interactive");
      if(result.starting||result.activating)setTimeout(()=>void pulse().catch(()=>{}),2500);
    }
    await pulse();
  }
  let refresh: ReturnType<typeof setTimeout>;
  cleanup(()=>{active=false;appearance.dispose();clearTimeout(refresh);for(const toast of notices.values())feedback.close(toast);notices.clear();});

  async function invoke(operation:string,input:object) {
    const body = JSON.stringify({format:1,id:"reminder",operationId:"platform.notifications."+operation,input});
    const reply = JSON.parse(await host.call<string>("command",body));
    if (!reply.ok) throw new Error(reply.code);
    return reply.result;
  }
  async function readPending() {
    try {
      const page = await invoke("list",{feed:"pending",limit:10});
      const pending = page.items as Reminder[];
      if (!active) return;
      unread.set(page.unreadCount);
      for(const [jobId,toast] of notices)if(!pending.some(item=>item.jobId===jobId)){feedback.close(toast);notices.delete(jobId);}
      for (const item of pending) {
        if (!active || seen.has(item.jobId) || item.status==="dispatching") continue;
        seen.add(item.jobId);
        if (initial || item.fireAt<started-1500 || !["unavailable","permission-denied","failed"].includes(item.status)) continue;
        if (feedback.visible().length>=3 || !await host.call<boolean>("claimToast",item.jobId) || !active) continue;
        const toast=feedback.show(item.payload.title[language()],{key:"reminder-"+item.jobId,tone:"warning",duration:9000,
          action:{label:language()==="zh"?"查看":"View",run:()=>void invoke("open",{jobId:item.jobId}).catch(()=>{})}});
        notices.set(item.jobId,toast);
      }
      initial=false;
    } catch {
      for(const toast of notices.values())feedback.close(toast);
      notices.clear();
    } finally {
      if (active) refresh=setTimeout(readPending,3000);
    }
  }
  async function start(){
    state.set("");
    try{
      const value=await host.call<unknown>("ready",true);
      if(!active)return;
      const next:HostSeed=value==="zh"||value==="en"?{language:value,safe:true}:typeof value==="string"?JSON.parse(value):{safe:true};
      seed.set(next);
      if(next.picker)return;
      const packet=JSON.stringify({format:1,id:"startup",operationId:"system.status",input:{}});
      const receipt=JSON.parse(await host.call<string>("command",packet));
      if(!receipt.ok)throw Error(receipt.code);
      if(next.safe===false)void listThemes().then(rows=>{if(active)packages.set(rows);}).catch(()=>{});
      if(next.desktop||next.browser){
        const current=await readWorkbench(),plugins=await readPlugins();
        if(active)session.set({current,plugins});
        if(active&&next.desktop)requestAnimationFrame(()=>void signalReady().catch(()=>{}));
      }
      if(active)void readPending();
    }catch(reason){
      if(!active)return;
      state.set(reason instanceof Error?reason.message:"capability_unavailable");
      if(seed().desktop||seed().browser)serviceRecovery(language(),start,!!seed().desktop);
    }
  }
  void start();
  return <View class="flex-1" style={{backgroundColor:tokens().canvas}}>
    {seed().picker?<DataSpacePicker seed={seed()} locale={language()} language={appearance.writeLanguage}/>:
    session()?<Desktop appearance={appearance} seed={seed()} initial={session()!.current} plugins={session()!.plugins} locale={language()} unread={unread()}/>:
    <>{seed().desktop&&<Titlebar name={seed().spaceName||"Reeflat"} locale={language()} fullscreen={()=>{}}/>}
    <View class="flex-1 items-center justify-center" style={{padding:24,gap:16}}>
      <Text class="font-semibold" style={{color:tokens().text,fontSize:parseFloat(tokens()["type-size-title"])}}>Reeflat</Text>
      {!!state()&&<><Text role="alert" style={{color:tokens().danger}}>{state()}</Text><Button label={language()==="zh"?"重试":"Retry"} variant="primary" press={start}/></>}
    </View></>}
    <LayerHost/><FeedbackHost locale={language()} titlebar={seed().desktop?34:0}/>
  </View>;
}
mount(StartupScreen);
