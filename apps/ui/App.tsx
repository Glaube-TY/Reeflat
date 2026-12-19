import { cleanup, colorScheme, host, Image, mount, signal, Text, View, windowSize } from "nsh";
import closeIcon from "./icons/reeflat-close.svg";
import { light, dark } from "./kestrel";

type Reminder = {jobId:string, status:string, fireAt:number, payload:{title:{zh:string,en:string}}};

function StartupScreen() {
  const tokens = () => colorScheme() === "dark" ? dark : light;
  const state = signal("");
  const language = signal<"zh"|"en">("zh");
  const messages = signal<Reminder[]>([]);
  const seen = new Set<string>();
  const started = Date.now();
  let active = true;
  let initial = true;
  let refresh: ReturnType<typeof setTimeout>;
  cleanup(()=>{active=false;clearTimeout(refresh);});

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
      messages.set(messages().filter(message=>pending.some(item=>item.jobId===message.jobId)));
      for (const item of pending) {
        if (!active || seen.has(item.jobId) || item.status==="dispatching") continue;
        seen.add(item.jobId);
        if (initial || item.fireAt<started-1500 || !["unavailable","permission-denied","failed"].includes(item.status)) continue;
        if (messages().length>=3 || !await host.call<boolean>("claimToast",item.jobId) || !active) continue;
        messages.set([...messages(),item]);
      }
      initial=false;
    } catch {
      messages.set([]);
    } finally {
      if (active) refresh=setTimeout(readPending,3000);
    }
  }
  function ReminderToast({item}:{item:Reminder}) {
    const px=(name:keyof typeof light)=>parseFloat(tokens()[name]);
    let remaining=9000;
    let since=0;
    let timer:ReturnType<typeof setTimeout>|undefined;
    let hover=false;
    let focus=false;
    function dismiss(){
      messages.set(messages().filter(entry=>entry.jobId!==item.jobId));
    }
    function schedule(){
      if (timer!==undefined) {
        clearTimeout(timer);
        timer=undefined;
        remaining=Math.max(0,remaining-(Date.now()-since));
      }
      if (!hover && !focus) {
        since=Date.now();
        timer=setTimeout(dismiss,remaining);
      }
    }
    schedule();
    cleanup(()=>clearTimeout(timer));
    const button={onFocus:()=>{focus=true;schedule();},onBlur:()=>{focus=false;schedule();}};
    return <View class="flex-row items-center" onMouseEnter={()=>{hover=true;schedule();}} onMouseLeave={()=>{hover=false;schedule();}}
      style={{backgroundColor:tokens()["alert-bg"],borderColor:tokens()["alert-border"],borderWidth:px("border-width"),borderRadius:px("alert-radius"),gap:px("space")*3,paddingVertical:px("space")*3,paddingHorizontal:px("space")*4}}>
      <Text class="flex-1" style={{color:tokens()["alert-text"]}}>{item.payload.title[language()]}</Text>
      <View {...button} role="button" onPress={()=>{dismiss();void invoke("open",{jobId:item.jobId}).catch(()=>{});}}>
        <Text style={{color:tokens()["alert-text"]}}>{language()==="zh"?"查看":"View"}</Text>
      </View>
      <View {...button} role="button" accessibilityLabel={language()==="zh"?"关闭通知":"Dismiss notification"} onPress={dismiss}>
        <Image src={closeIcon} style={{width:16,height:16,tintColor:tokens()["alert-text"]}}/>
      </View>
    </View>;
  }
  const packet = JSON.stringify({format:1,id:"startup",operationId:"system.status",input:{}});
  host.call<string>("command", packet).then(reply => {
    const receipt = JSON.parse(reply);
    if (!receipt.ok) state.set(receipt.code);
    else host.call<unknown>("ready",true).then(locale=>{
      if (locale==="zh"||locale==="en") {
        language.set(locale);
        void readPending();
      }
    });
  }).catch(() => state.set("capability_unavailable"));
  return <View class="flex-1 items-center justify-center" style={{ backgroundColor:tokens().canvas, padding:24, gap:16 }}>
    <Text class="font-semibold" style={{ color:tokens().text, fontSize:parseFloat(tokens()["type-size-title"]) }}>Reeflat</Text>
    {state() !== "" && <Text style={{color:tokens().danger}}>{state()}</Text>}
    {messages().length>0 && <View class="absolute" style={{top:16,right:16,gap:8,width:Math.min(parseFloat(tokens()["toast-width"]),windowSize().width-32)}}>
      {messages().map(item=><ReminderToast item={item}/>)}
    </View>}
  </View>;
}
mount(StartupScreen);
