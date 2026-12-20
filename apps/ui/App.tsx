import { cleanup, host, mount, signal, Text, View } from "nsh";
import {LayerHost} from "./LayerHost";
import {FeedbackHost,feedback} from "./Notifications";
import {appearanceTokens as tokens,attachAppearance,hostAppearanceStore,type AppearanceSeed} from "./native-appearance";
import {listThemes} from "./theme-resources";
import type {ThemePackage} from "./appearance";

type Reminder = {jobId:string, status:string, fireAt:number, payload:{title:{zh:string,en:string}}};

function StartupScreen() {
  const state = signal("");
  const seed=signal<AppearanceSeed>({safe:true});
  const packages=signal<ThemePackage[]>([]);
  const appearance=attachAppearance({
    source:()=>seed().systemLanguage??"system",
    safe:()=>seed().safe!==false,
    locales:()=>[seed().systemLanguage??"zh"],
    packages,
    store:hostAppearanceStore(seed),
  });
  const language=appearance.language;
  const notices = new Map<string,number>();
  const seen = new Set<string>();
  const started = Date.now();
  let active = true;
  let initial = true;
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
  const packet = JSON.stringify({format:1,id:"startup",operationId:"system.status",input:{}});
  host.call<string>("command", packet).then(reply => {
    const receipt = JSON.parse(reply);
    if (!receipt.ok) state.set(receipt.code);
    else host.call<unknown>("ready",true).then(value=>{
      if(!active)return;
      if(value==="zh"||value==="en")seed.set({language:value,safe:true});
      else if(typeof value==="string"){
       const next=JSON.parse(value) as ReturnType<typeof seed>;
       seed.set(next);
       if(next.safe===false)void listThemes().then(rows=>{if(active)packages.set(rows);}).catch(()=>{});
      }
      void readPending();
    });
  }).catch(() => state.set("capability_unavailable"));
  return <View class="flex-1 items-center justify-center" style={{ backgroundColor:tokens().canvas, padding:24, gap:16 }}>
    <Text class="font-semibold" style={{ color:tokens().text, fontSize:parseFloat(tokens()["type-size-title"]),fontFamily:tokens()["type-font-family"] }}>Reeflat</Text>
    {state() !== "" && <Text style={{color:tokens().danger}}>{state()}</Text>}
    <LayerHost/><FeedbackHost locale={language()}/>
  </View>;
}
mount(StartupScreen);
