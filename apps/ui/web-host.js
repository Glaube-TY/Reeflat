const sessionKey = "reeflat_session_token";
const coarse=typeof window!=="undefined"?window.matchMedia("(pointer: coarse)"):undefined;
const mobile=!!coarse?.matches&&Math.min(screen.width,screen.height,window.innerWidth)<=600;
const viewMode=mobile?"mobile":"desktop";
const searches=new Map();
const uploadColors={"light":{"background":"#0065d9","color":"#ffffff"},"dark":{"background":"#65acff","color":"#071527"}};
function localAppearance(){
  const mode=localStorage.getItem("reeflat.appearanceMode");
  return mode==="light"||mode==="dark"?mode:"system";
}
function protectDraft(event){
  event.preventDefault();
  event.returnValue=true;
}
async function attachmentRequest(path,body,media,position){
  await ensureClient();
  const headers={Authorization:"Bearer "+sessionStorage.getItem(sessionKey),"Content-Type":media,"X-Reeflat-View-Client":client,"X-Reeflat-Context":context};
  if(position)headers["X-Reeflat-Paste"]=position;
  if(path==="extension")await authorizeExtension(headers);
  if(path==="upload"||path==="document"||path==="difference"||path==="extension")return new Promise((resolve,reject)=>{
    const request=new XMLHttpRequest(),status=document.createElement("output");
    const note=path==="document";
    if(note)headers["X-Reeflat-Document"]=encodeURIComponent(body.name);
    request.open("POST",note?"/api/documents/import":"/api/attachments/"+path);
    for(const [name,value] of Object.entries(headers))request.setRequestHeader(name,value);
    request.responseType="json";
    status.style.cssText="position:fixed;top:8px;left:50%;transform:translateX(-50%);max-width:85vw;z-index:2147483647;pointer-events:none;border-radius:6px;padding:8px 12px;font:14px system-ui";
    const mode=localAppearance();
    const dark=mode==="dark"||mode==="system"&&window.matchMedia("(prefers-color-scheme: dark)").matches;
    Object.assign(status.style,dark?uploadColors.dark:uploadColors.light);
    status.role="status";
    const start=performance.now();
    let last=start;
    request.upload.onprogress=event=>{
      const now=performance.now();
      if(now-last<300)return;
      last=now;
      status.textContent=(event.loaded/1048576).toFixed(1)+" / "+((body.size??body.byteLength)/1048576).toFixed(1)+" MiB · "+(event.loaded/1048576*1000/(now-start)).toFixed(1)+" MiB/s";
      if(!status.isConnected)document.body.append(status);
    };
    request.onloadend=()=>{
      status.remove();
      if(request.status===403&&path==="extension"){
        extensionGrant=undefined;
        reject(Error("forbidden"));
      }else if(request.response&&(request.status===200||request.status===507||(note||path==="extension")&&request.status===422))resolve(request.response);
      else reject(Error("attachment_unavailable"));
    };
    request.send(body);
  });
  const response=await fetch("/api/attachments/"+path,{method:"POST",redirect:"error",credentials:"omit",cache:"no-store",headers,body});
  if(!response.ok&&response.status!==507)throw Error("attachment_unavailable");
  return response.json();
}
function chooseAttachments(kind="upload"){
  return new Promise((resolve,reject)=>{
    const input=document.createElement("input");
    input.type="file";input.multiple=kind==="upload";
    if(kind==="document")input.accept=".md,.markdown,.txt,.text";
    const archive=kind==="difference"||kind==="extension";
    if(archive)input.accept=".zip";
    input.oncancel=()=>resolve("false");
    input.onchange=async()=>{
      try{
        if(kind!=="upload"){
          const file=input.files[0];
          if(!file)return resolve("false");
          if(archive&&(!file.name.toLowerCase().endsWith(".zip")||!Number.isSafeInteger(file.size)||file.size<=0))throw Error("invalid_argument");
          const result=await attachmentRequest(kind,file,"application/octet-stream");
          if(kind==="difference"){
            if(!result.id||result.size!==file.size)throw Error("invalid_argument");
            return resolve(JSON.stringify({...result,name:file.name}));
          }
          return resolve(JSON.stringify(result));
        }
        const files=[];
        for(const file of input.files){
          if(!Number.isSafeInteger(file.size)||file.size<=0)throw Error("invalid_attachment");
          const capacity=await attachmentRequest("capacity",String(file.size),"text/plain");
          if(capacity.required)return resolve(JSON.stringify(capacity));
          const receipt=await attachmentRequest("upload",file,"application/octet-stream");
          if(receipt.required)return resolve(JSON.stringify(receipt));
          files.push({...receipt,name:file.name});
        }
        resolve(JSON.stringify(files));
      }catch(error){reject(error);}
    };
    input.click();
  });
}
async function saveAuthorized(packet){
  const grant=await attachmentRequest("grant",packet,"application/json");
  const form=document.createElement("form"),field=document.createElement("input");
  form.action="/api/attachments/download";form.method="post";
  field.type="hidden";field.name="ticket";field.value=grant.ticket;
  form.append(field);document.body.append(form);
  try{form.submit();return '"started"';}finally{form.remove();}
}
let downloading=false;
async function downloadAttachment(packet){
  if(downloading)throw Error("busy");
  if(typeof packet!=="string"||packet.length>1401000)throw Error("invalid_argument");
  const {kind,name,contentBase64}=JSON.parse(packet);
  if(kind!=="attachment"||typeof name!=="string"||!name||name.length>255||name.includes("..")||/[\\/:*?"<>|\x00-\x1f\x7f-\x9f]|[. ]$/.test(name)||
    /^(con|prn|aux|nul|conin\$|conout\$|(?:com|lpt)[0-9¹²³]) *(?:\.|$)/i.test(name)||
    typeof contentBase64!=="string"||!contentBase64||contentBase64.length>1398104||contentBase64.length%4)throw Error("invalid_argument");
  const binary=atob(contentBase64);
  if(!binary.length||binary.length>1048576||btoa(binary)!==contentBase64)throw Error("invalid_argument");
  const url=URL.createObjectURL(new Blob([Uint8Array.from(binary,c=>c.charCodeAt(0))],{type:"application/octet-stream"}));
  downloading=true;
  try{
    const link=document.createElement("a");
    link.download=name;
    link.href=url;
    link.click();
    await new Promise(resolve=>setTimeout(resolve,0));
    return JSON.stringify("started");
  }finally{
    URL.revokeObjectURL(url);
    downloading=false;
  }
}
let client,opening,context,safe,safeMode,theme,extensionGrant;
async function acquire(recover=true){
  const cached=sessionStorage.getItem(sessionKey);
  const token=cached||await (pending??=login().finally(()=>{pending=undefined;}));
  const headers={Authorization:"Bearer "+token,"X-Reeflat-View-Mode":viewMode};
  const lease=await fetch("/api/views/client",{method:"POST",headers,credentials:"omit",redirect:"error",cache:"no-store",signal:AbortSignal.timeout(30000)});
  if(lease.status===401){
    if(sessionStorage.getItem(sessionKey)===token)sessionStorage.removeItem(sessionKey);
    if(cached&&recover)return acquire(false);
  }
  if(!lease.ok)throw new Error("view_unavailable");
  const nextContext=lease.headers.get("X-Reeflat-Context"),nextClient=lease.headers.get("X-Reeflat-View-Client");
  if(!nextContext||!nextClient||sessionStorage.getItem(sessionKey)!==token)throw new Error("view_unavailable");
  context=nextContext;
  safe=lease.headers.get("X-Reeflat-Safe")!=="0";
  safeMode=lease.headers.get("X-Reeflat-Safe-Mode")!=="0";
  theme=lease.headers.get("X-Reeflat-Theme");
  client=nextClient;
}
async function ensureClient(){
  if(!client)await (opening??=acquire().finally(()=>{opening=undefined;}));
}
let pending;

function login(management) {
  const zh = (localStorage.getItem("reeflat.language") || navigator.language).startsWith("zh");
  const panel = document.createElement("dialog");
  panel.style.cssText = "padding:0;border:none;max-width:100%;max-height:100%;width:100%;height:100%;margin:0";
  const wrapper = document.createElement("div");
  wrapper.dataset.rfMode=localAppearance();
  panel.append(wrapper);
  const root = wrapper.attachShadow({mode:"closed"});
  root.innerHTML = `<style>
:host {
  --rf-p-light-canvas: #f5f5f7;
  --rf-p-light-surface: #ffffff;
  --rf-p-light-accent: #005bbf;
  --rf-p-dark-canvas: #141416;
  --rf-p-dark-surface: #1f1f22;
  --rf-p-dark-accent: #88bfff;
  --rf-light-canvas: var(--rf-p-light-canvas);
  --rf-light-surface: var(--rf-p-light-surface);
  --rf-light-surface-soft: #f1f2f5;
  --rf-light-surface-hover: rgb(24 32 54 / 5%);
  --rf-light-surface-selected: rgb(24 32 54 / 9%);
  --rf-light-text: #1c1c1e;
  --rf-light-text-secondary: #45464c;
  --rf-light-text-muted: #5a5d66;
  --rf-light-border: rgb(29 29 31 / 12%);
  --rf-light-border-strong: rgb(29 29 31 / 25%);
  --rf-light-accent: var(--rf-p-light-accent);
  --rf-light-primary-bg: #0065d9;
  --rf-light-primary-fg: #ffffff;
  --rf-light-primary-hover: #005bc7;
  --rf-light-primary-active: #004ca8;
  --rf-light-danger: #bc2635;
  --rf-light-selection: color-mix(in srgb,var(--rf-light-primary-bg) 20%,transparent);
  --rf-light-caret: var(--rf-light-text);
  --rf-light-disabled-bg: #ebecf0;
  --rf-light-disabled-text: #62646e;
  --rf-light-on-accent: #ffffff;
  --rf-dark-canvas: var(--rf-p-dark-canvas);
  --rf-dark-surface: var(--rf-p-dark-surface);
  --rf-dark-surface-soft: #29292e;
  --rf-dark-surface-hover: rgb(255 255 255 / 6%);
  --rf-dark-surface-selected: rgb(255 255 255 / 10%);
  --rf-dark-text: #f1f1f3;
  --rf-dark-text-secondary: #c5c5cd;
  --rf-dark-text-muted: #afb0bb;
  --rf-dark-border: rgb(255 255 255 / 14%);
  --rf-dark-border-strong: rgb(255 255 255 / 28%);
  --rf-dark-accent: var(--rf-p-dark-accent);
  --rf-dark-primary-bg: #65acff;
  --rf-dark-primary-fg: #071527;
  --rf-dark-primary-hover: #81bbff;
  --rf-dark-primary-active: #4799f6;
  --rf-dark-danger: #ff949a;
  --rf-dark-selection: color-mix(in srgb,var(--rf-dark-primary-bg) 28%,transparent);
  --rf-dark-caret: var(--rf-dark-text);
  --rf-dark-disabled-bg: #313137;
  --rf-dark-disabled-text: #adaeb9;
  --rf-dark-on-accent: #101217;
  --rf-type-font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", "Noto Sans SC", Inter, Roboto, "Helvetica Neue", Arial, sans-serif;
  --rf-type-font-size: 14px;
  --rf-type-size-small: 12px;
  --rf-type-size-label: 13px;
  --rf-type-weight-regular: 400;
  --rf-type-weight-medium: 500;
  --rf-type-weight-strong: 600;
  --rf-type-line-height: 1.5;
  --rf-space: 4px;
  --rf-border-width: 1px;
  --rf-border-style: solid;
  --rf-radius: 8px;
  --rf-control-height-sm: 32px;
  --rf-control-height: 36px;
  --rf-control-height-lg: 40px;
  --rf-control-padding-x: 12px;
  --rf-control-padding-y: 6px;
  --rf-icon-button-size: 32px;
  --rf-disabled-opacity: .55;
  --rf-focus-width: 1px;
  --rf-focus-offset: 2px;
  --rf-focus-color: var(--rf-accent);
  --rf-motion-fast: 140ms;
  --rf-motion-easing: cubic-bezier(.16,1,.3,1);
  --rf-button-bg: var(--rf-surface);
  --rf-button-text: var(--rf-text);
  --rf-button-border: var(--rf-border);
  --rf-button-border-width: var(--rf-border-width);
  --rf-button-border-style: var(--rf-border-style);
  --rf-button-radius: var(--rf-radius);
  --rf-button-shadow: none;
  --rf-button-hover-bg: var(--rf-surface-hover);
  --rf-button-hover-border: var(--rf-border-strong);
  --rf-button-active-bg: var(--rf-surface-selected);
  --rf-button-disabled-bg: var(--rf-disabled-bg);
  --rf-button-disabled-text: var(--rf-disabled-text);
  --rf-button-primary-bg: var(--rf-primary-bg);
  --rf-button-primary-text: var(--rf-primary-fg);
  --rf-button-primary-hover-bg: var(--rf-primary-hover);
  --rf-button-primary-active-bg: var(--rf-primary-active);
  --rf-text-button-text: var(--rf-text-muted);
  --rf-text-button-hover-text: var(--rf-text-secondary);
  --rf-text-button-font-size: var(--rf-type-size-small);
  --rf-text-button-min-height: 24px;
  --rf-text-button-padding: calc(var(--rf-space) / 2) var(--rf-space);
  --rf-text-button-hover-decoration: underline;
  --rf-input-bg: var(--rf-surface);
  --rf-input-text: var(--rf-text);
  --rf-input-placeholder: var(--rf-text-muted);
  --rf-input-border: var(--rf-border);
  --rf-input-border-width: var(--rf-border-width);
  --rf-input-border-style: var(--rf-border-style);
  --rf-input-radius: var(--rf-radius);
  --rf-input-hover-border: var(--rf-border-strong);
  --rf-input-focus-border: var(--rf-focus-color);
  --rf-input-shadow: none;
  --rf-input-disabled-bg: var(--rf-disabled-bg);
  --rf-toggle-accent: var(--rf-primary-bg);
  --rf-card-bg: var(--rf-surface);
  --rf-card-border: var(--rf-border);
  --rf-card-border-width: var(--rf-border-width);
  --rf-card-border-style: var(--rf-border-style);
  --rf-card-radius: 12px;
  --rf-menu-radius: calc(var(--rf-radius) + var(--rf-space));
  --rf-dialog-bg: var(--rf-surface);
  --rf-dialog-radius: var(--rf-menu-radius);
  --rf-dialog-shadow: var(--rf-menu-shadow);
  --rf-button-danger-text: var(--rf-on-accent);
  --rf-input-invalid-border: var(--rf-danger);
}
:host {
  --rf-canvas: var(--rf-light-canvas);
  --rf-surface: var(--rf-light-surface);
  --rf-surface-soft: var(--rf-light-surface-soft);
  --rf-surface-hover: var(--rf-light-surface-hover);
  --rf-surface-selected: var(--rf-light-surface-selected);
  --rf-text: var(--rf-light-text);
  --rf-text-secondary: var(--rf-light-text-secondary);
  --rf-text-muted: var(--rf-light-text-muted);
  --rf-border: var(--rf-light-border);
  --rf-border-strong: var(--rf-light-border-strong);
  --rf-accent: var(--rf-light-accent);
  --rf-primary-bg: var(--rf-light-primary-bg);
  --rf-primary-fg: var(--rf-light-primary-fg);
  --rf-primary-hover: var(--rf-light-primary-hover);
  --rf-primary-active: var(--rf-light-primary-active);
  --rf-danger: var(--rf-light-danger);
  --rf-selection: var(--rf-light-selection);
  --rf-caret: var(--rf-light-caret);
  --rf-disabled-bg: var(--rf-light-disabled-bg);
  --rf-disabled-text: var(--rf-light-disabled-text);
  --rf-on-accent: var(--rf-light-on-accent);
  --rf-card-shadow: 0 1px 2px rgb(15 23 42 / 4%), inset 0 1px 0 transparent;
  --rf-menu-shadow: 0 2px 6px rgb(20 25 40 / 5%), 0 12px 36px -6px rgb(20 25 40 / 16%);
  --rf-color-scheme: light;
}
:host([data-rf-mode=dark]) {
  --rf-canvas: var(--rf-dark-canvas);
  --rf-surface: var(--rf-dark-surface);
  --rf-surface-soft: var(--rf-dark-surface-soft);
  --rf-surface-hover: var(--rf-dark-surface-hover);
  --rf-surface-selected: var(--rf-dark-surface-selected);
  --rf-text: var(--rf-dark-text);
  --rf-text-secondary: var(--rf-dark-text-secondary);
  --rf-text-muted: var(--rf-dark-text-muted);
  --rf-border: var(--rf-dark-border);
  --rf-border-strong: var(--rf-dark-border-strong);
  --rf-accent: var(--rf-dark-accent);
  --rf-primary-bg: var(--rf-dark-primary-bg);
  --rf-primary-fg: var(--rf-dark-primary-fg);
  --rf-primary-hover: var(--rf-dark-primary-hover);
  --rf-primary-active: var(--rf-dark-primary-active);
  --rf-danger: var(--rf-dark-danger);
  --rf-selection: var(--rf-dark-selection);
  --rf-caret: var(--rf-dark-caret);
  --rf-disabled-bg: var(--rf-dark-disabled-bg);
  --rf-disabled-text: var(--rf-dark-disabled-text);
  --rf-on-accent: var(--rf-dark-on-accent);
  --rf-card-shadow: 0 1px 2px rgb(0 0 0 / 24%), inset 0 1px 0 rgb(255 255 255 / 4%);
  --rf-menu-shadow: 0 2px 8px rgb(0 0 0 / 18%), 0 14px 38px -6px rgb(0 0 0 / 42%);
  --rf-dialog-bg: #28282c;
  --rf-color-scheme: dark;
}
@media (prefers-color-scheme: dark) {
  :host(:not([data-rf-mode=light])) {
    --rf-canvas: var(--rf-dark-canvas);
    --rf-surface: var(--rf-dark-surface);
    --rf-surface-soft: var(--rf-dark-surface-soft);
    --rf-surface-hover: var(--rf-dark-surface-hover);
    --rf-surface-selected: var(--rf-dark-surface-selected);
    --rf-text: var(--rf-dark-text);
    --rf-text-secondary: var(--rf-dark-text-secondary);
    --rf-text-muted: var(--rf-dark-text-muted);
    --rf-border: var(--rf-dark-border);
    --rf-border-strong: var(--rf-dark-border-strong);
    --rf-accent: var(--rf-dark-accent);
    --rf-primary-bg: var(--rf-dark-primary-bg);
    --rf-primary-fg: var(--rf-dark-primary-fg);
    --rf-primary-hover: var(--rf-dark-primary-hover);
    --rf-primary-active: var(--rf-dark-primary-active);
    --rf-danger: var(--rf-dark-danger);
    --rf-selection: var(--rf-dark-selection);
    --rf-caret: var(--rf-dark-caret);
    --rf-disabled-bg: var(--rf-dark-disabled-bg);
    --rf-disabled-text: var(--rf-dark-disabled-text);
    --rf-on-accent: var(--rf-dark-on-accent);
    --rf-card-shadow: 0 1px 2px rgb(0 0 0 / 24%), inset 0 1px 0 rgb(255 255 255 / 4%);
    --rf-menu-shadow: 0 2px 8px rgb(0 0 0 / 18%), 0 14px 38px -6px rgb(0 0 0 / 42%);
    --rf-dialog-bg: #28282c;
    --rf-color-scheme: dark;
  }
}
:host { color-scheme:var(--rf-color-scheme); font:var(--rf-type-weight-regular) var(--rf-type-font-size)/var(--rf-type-line-height) var(--rf-type-font-family); color:var(--rf-text); background:var(--rf-canvas); accent-color:var(--rf-toggle-accent); caret-color:var(--rf-caret); -webkit-font-smoothing:antialiased; }
*,*::before,*::after { box-sizing:border-box; }
body { margin:0; }
[hidden] { display:none !important; }
button,input,select,textarea,output { font:inherit; color:inherit; }
::selection { background:var(--rf-selection); }
::placeholder { color:var(--rf-input-placeholder); opacity:1; }
:focus-visible { outline:var(--rf-focus-width) solid var(--rf-focus-color); outline-offset:var(--rf-focus-offset); }
:host[data-rf-focus-mode=pointer] :is(button,a[href],[role=button],[role=switch],[role=tab],[role=menuitem],[data-rf-summary-item]):focus-visible { outline:none; }
:where(button,input[type=button],input[type=submit],input[type=reset],[data-rf-ui=button]) { display:inline-flex; align-items:center; justify-content:center; gap:calc(var(--rf-space) * 2); min-height:var(--rf-control-height); padding:var(--rf-control-padding-y) var(--rf-control-padding-x); border:var(--rf-button-border-width) var(--rf-button-border-style) var(--rf-button-border); border-radius:var(--rf-button-radius); background:var(--rf-button-bg); color:var(--rf-button-text); box-shadow:var(--rf-button-shadow); cursor:pointer; text-decoration:none; vertical-align:middle; transition:background-color var(--rf-motion-fast) var(--rf-motion-easing),border-color var(--rf-motion-fast) var(--rf-motion-easing); }
@media (hover:hover) {
 :where(button,input[type=button],input[type=submit],input[type=reset],[data-rf-ui=button]):hover:not(:disabled):not([aria-disabled=true]) { background:var(--rf-button-hover-bg); border-color:var(--rf-button-hover-border); }
}
:where(button,input[type=button],input[type=submit],input[type=reset],[data-rf-ui=button]):active:not(:disabled):not([aria-disabled=true]) { background:var(--rf-button-active-bg); }
:where(button,input,[data-rf-ui=button]):is([data-primary],[type=submit]:not(:where([data-rf-variant])),[data-rf-variant=primary]) { background:var(--rf-button-primary-bg); color:var(--rf-button-primary-text); border-color:var(--rf-button-primary-bg); }
@media (hover:hover) {
 :where(button,input,[data-rf-ui=button]):is([data-primary],[type=submit]:not(:where([data-rf-variant])),[data-rf-variant=primary]):hover:not(:disabled) { background:var(--rf-button-primary-hover-bg); }
}
:where(button,input,[data-rf-ui=button]):is([data-primary],[type=submit]:not(:where([data-rf-variant])),[data-rf-variant=primary]):active:not(:disabled) { background:var(--rf-button-primary-active-bg); }
:where(button,input,[data-rf-ui=button])[data-rf-variant=danger] { background:var(--rf-danger); color:var(--rf-button-danger-text); border-color:var(--rf-danger); }
@media (hover:hover) {
 :where(button,input,[data-rf-ui=button])[data-rf-variant=danger]:hover:not(:disabled) { background:color-mix(in srgb,var(--rf-danger) 88%,var(--rf-button-danger-text)); }
}
:where(button,input,[data-rf-ui=button])[data-rf-variant=danger]:active:not(:disabled) { background:color-mix(in srgb,var(--rf-danger) 76%,var(--rf-button-danger-text)); }
:where(button,input,[data-rf-ui=button])[data-rf-variant=link] { border-color:transparent; background:transparent; color:var(--rf-accent); box-shadow:none; text-decoration:underline; text-underline-offset:.18em; }
:where(button,input[type=button],input[type=submit],input[type=reset],[data-rf-ui=button]):is(:disabled,[aria-disabled=true]) { background:var(--rf-button-disabled-bg); color:var(--rf-button-disabled-text); border-color:var(--rf-button-border); opacity:var(--rf-disabled-opacity); cursor:default; }
:where(button,input,[data-rf-ui=button])[data-rf-variant=ghost] { border:0; background:transparent; box-shadow:none; }
:where(button,input,[data-rf-ui=button])[data-rf-variant=text] { width:fit-content; max-width:100%; min-width:0; min-height:var(--rf-text-button-min-height); padding:var(--rf-text-button-padding); border:0; border-radius:0; background:transparent; color:var(--rf-text-button-text); box-shadow:none; font-size:var(--rf-text-button-font-size); }
:where(button,input,[data-rf-ui=button])[data-rf-variant=text]:active:not(:disabled):not([aria-disabled=true]) { background:transparent; color:var(--rf-text-button-hover-text); text-decoration:var(--rf-text-button-hover-decoration); text-underline-offset:.18em; }
@media (hover:hover) {
 :where(button,input,[data-rf-ui=button])[data-rf-variant=text]:hover:not(:disabled):not([aria-disabled=true]) { background:transparent; color:var(--rf-text-button-hover-text); text-decoration:var(--rf-text-button-hover-decoration); text-underline-offset:.18em; }
}
:where(button,input,[data-rf-ui=button])[data-rf-variant=text]:is(:disabled,[aria-disabled=true]) { background:transparent; color:var(--rf-button-disabled-text); }
:where(button,[data-rf-ui=button])[aria-busy=true] { cursor:progress; }
:where(button,input,select,[data-rf-ui=button])[data-rf-size=sm] { min-height:var(--rf-control-height-sm); font-size:var(--rf-type-size-label); }
:where(button,input,select,[data-rf-ui=button])[data-rf-size=lg] { min-height:var(--rf-control-height-lg); }
:where(button,[data-rf-ui=button])[data-rf-size=icon] { width:var(--rf-icon-button-size); min-width:var(--rf-icon-button-size); height:var(--rf-icon-button-size); min-height:var(--rf-icon-button-size); padding:0; }
:where(input:not(:is([type=hidden],[type=checkbox],[type=radio],[type=range],[type=color],[type=button],[type=submit],[type=reset],[type=image])),textarea,select) { min-height:var(--rf-control-height); min-width:0; max-width:100%; padding:var(--rf-control-padding-y) var(--rf-control-padding-x); background:var(--rf-input-bg); color:var(--rf-input-text); border:var(--rf-input-border-width) var(--rf-input-border-style) var(--rf-input-border); border-radius:var(--rf-input-radius); box-shadow:var(--rf-input-shadow); }
:where(input,textarea,select):not(:disabled):hover { border-color:var(--rf-input-hover-border); }
:where(input,textarea,select):not(:disabled):focus { border-color:var(--rf-input-focus-border); }
:is(input:not(:is([type=hidden],[type=checkbox],[type=radio],[type=range],[type=color],[type=button],[type=submit],[type=reset],[type=image])),textarea,select):focus { outline:none; }
:where(input,textarea)[readonly] { background:var(--rf-surface-soft); }
:where(input,textarea,select):disabled { background-color:var(--rf-input-disabled-bg); color:var(--rf-disabled-text); cursor:default; }
:where(input,textarea,select):is([aria-invalid=true],:user-invalid):not(:disabled) { border-color:var(--rf-input-invalid-border); }
[data-rf-ui=field] { display:grid; gap:calc(var(--rf-space) * 1.5); min-width:0; }
[data-rf-ui=field] > :is(input:not([type=checkbox]):not([type=radio]),select,textarea) { width:100%; }
[data-rf-ui=field] > label,legend { font-weight:var(--rf-type-weight-medium); }
[data-rf-ui=help],[data-rf-ui=error] { margin:0; font-size:var(--rf-type-size-small); color:var(--rf-text-muted); }
[data-rf-ui=error] { color:var(--rf-danger); }
[data-rf-ui=card] { min-width:0; background:var(--rf-card-bg); border:var(--rf-card-border-width) var(--rf-card-border-style) var(--rf-card-border); border-radius:var(--rf-card-radius); box-shadow:var(--rf-card-shadow); overflow:hidden; }
[data-rf-ui=card] > :is(header,footer),[data-rf-ui=card-body] { padding:calc(var(--rf-space) * 4); }
[data-rf-ui=card][data-rf-part=extension-card] > footer { display:flex; align-items:center; justify-content:space-between; flex-wrap:wrap; gap:calc(var(--rf-space) * 2); padding-top:0; border:0; }
[data-rf-ui=card] > header { border-bottom:var(--rf-border-width) var(--rf-border-style) var(--rf-border); font-weight:var(--rf-type-weight-strong); }
[data-rf-ui=card] > footer { border-top:var(--rf-border-width) var(--rf-border-style) var(--rf-border); }
[data-rf-part=brand] { font-size:calc(var(--rf-type-font-size) * 1.866667); font-weight:600; line-height:1.4; display:inline-flex; align-items:center; gap:calc(var(--rf-space) * 2); }
[data-rf-part=browser-access] { min-block-size:100dvh; display:grid; place-items:center; padding:calc(var(--rf-space) * 4); background:var(--rf-canvas); }
[data-rf-part=browser-access] > form { display:grid; gap:calc(var(--rf-space) * 4); inline-size:min(100%,calc(var(--rf-type-font-size) * 24)); padding:calc(var(--rf-space) * 6); background:var(--rf-dialog-bg); border-radius:var(--rf-dialog-radius); box-shadow:var(--rf-dialog-shadow); }
[data-rf-part=browser-access] :is(h1,p) { margin:0; }
[data-rf-part=browser-access] > form > button { min-block-size:var(--rf-control-height-lg); }
</style><main data-rf-part="browser-access">
  <form data-rf-ui="card" aria-labelledby="browser-access-title">
    <h1 id="browser-access-title" data-rf-part="brand"><svg width="24" height="24" aria-hidden="true" xmlns="http://www.w3.org/2000/svg" viewBox="0 0 684 684" fill="currentColor">
  <path d="M87 7h282c127 0 214 75 214 181 0 81-54 145-149 170L648 635h-54c-37 0-59-7-81-36L331 366H87v-76h275c80 0 134-43 134-102 0-58-44-99-123-99H180v152c-56-12-93-45-93-103V7Z"/>
  <path d="M85 436h245v70H176v170H85V436Z"/>
</svg>Reeflat</h1>
    <div data-rf-ui="field">
      <label for="browser-access-password">${zh?"访问密码":"Password"}</label>
      <input id="browser-access-password" type="password" autocomplete="current-password" required>
    </div>
    <p role="alert" data-rf-ui="error" hidden></p>
    <button type="submit" data-rf-variant="primary">${management?(zh?"验证并管理扩展":"Verify to manage extensions"):(zh?"打开工作台":"Open workspace")}</button>
    ${management?'<button type="button">'+(zh?"取消":"Cancel")+'</button>':""}
  </form>
</main>`;
  document.body.append(panel);
  panel.oncancel = event => event.preventDefault();
  panel.showModal();
  const form = root.querySelector("form");
  const input = root.querySelector("input");
  const error = root.querySelector("p");
  const button = root.querySelector("button");
  return new Promise((resolve,reject) => {
    if(management){
      const cancel=()=>{input.value="";panel.close();panel.remove();reject(Error("cancelled"));};
      panel.oncancel=cancel;
      root.querySelector('button[type="button"]').onclick=cancel;
    }
    form.onsubmit = async event => {
      event.preventDefault();
      if (button.disabled) return;
      button.disabled = input.disabled = true;
      form.setAttribute("aria-busy","true");
      try {
        const response = await fetch(management?"/api/auth/extensions":"/api/auth/login",{method:"POST",redirect:"error",credentials:"omit",cache:"no-store",headers:management||{"Content-Type":"application/json"},body:JSON.stringify({password:input.value})});
        if (!response.ok) throw response.status;
        const {token} = await response.json();
        if (typeof token !== "string" || token.length < 32 || token.length > 256) throw 503;
        if(!management)sessionStorage.setItem(sessionKey,token);
        input.value = "";
        panel.close();
        panel.remove();
        resolve(token);
      } catch (status) {
        error.hidden = false;
        error.textContent = status === 401 ? (zh?"访问密码不正确。":"Password is incorrect.") :
          status === 429 ? (zh?"尝试过于频繁，请稍后重试。":"Too many attempts. Try again later.") :
          (zh?"连接不可用，请稍后重试。":"Connection unavailable. Try again.");
      } finally {
        form.setAttribute("aria-busy","false");
        button.disabled = input.disabled = false;
      }
    };
  });
}

async function authorizeExtension(headers){
  const foreground=()=>active&&!document.hidden&&document.hasFocus()&&client===headers["X-Reeflat-View-Client"]&&headers.Authorization==="Bearer "+sessionStorage.getItem(sessionKey);
  if(!foreground())throw Error("forbidden");
  if(extensionGrant?.client!==client||performance.now()>=extensionGrant.until){
    const ticket=await login({...headers,"Content-Type":"application/json"});
    if(!foreground())throw Error("forbidden");
    extensionGrant={client,ticket,until:performance.now()+110000};
  }
  headers["X-Reeflat-Extension-Ticket"]=extensionGrant.ticket;
}

function retire() {
  extensionGrant=undefined;
  const token = sessionStorage.getItem(sessionKey);
  if (client && token) void fetch("/api/views/client",{method:"DELETE",credentials:"omit",redirect:"error",keepalive:true,
    headers:{Authorization:"Bearer "+token,"X-Reeflat-View-Client":client,"X-Reeflat-View-Mode":viewMode}}).catch(()=>{});
  client = undefined;
}
let active = true;
globalThis.window?.addEventListener("pagehide",()=>{active=false;retire();});
globalThis.window?.addEventListener("pageshow",()=>{active=true;});

async function claimToast(jobId) {
  const token = sessionStorage.getItem(sessionKey);
  if (!token || !navigator.locks || typeof jobId !== "string" || !/^[a-f0-9]{64}$/.test(jobId)) return false;
  const key = "reeflat-reminder-toast";
  return navigator.locks.request(key,()=>{
    if (!active || document.hidden || token !== sessionStorage.getItem(sessionKey)) return false;
    const previous = JSON.parse(localStorage.getItem(key) ?? "[]");
    if (!Array.isArray(previous) || previous.includes(jobId)) return false;
    localStorage.setItem(key,JSON.stringify([...previous.slice(-63),jobId]));
    return true;
  });
}

async function launcherIcon(packet){
 const {name,contentBase64}=JSON.parse(packet);
 if(typeof name!=="string"||!name||/[\\/:]/.test(name)||typeof contentBase64!=="string"||contentBase64.length>1398104)throw Error("invalid_argument");
 const raw=atob(contentBase64);
 if(!raw.length||raw.length>1048576||btoa(raw)!==contentBase64)throw Error("invalid_argument");
 const bytes=Uint8Array.from(raw,c=>c.charCodeAt(0));
 const view=new DataView(bytes.buffer);
 let w,h,mime;
 if(/\.png$/i.test(name)&&raw.startsWith("\x89PNG\r\n\x1a\n")&&raw.slice(12,16)==="IHDR"){
  w=view.getUint32(16);h=view.getUint32(20);mime="image/png";
 }else if(/\.gif$/i.test(name)&&/^GIF8[79]a/.test(raw)){
  w=view.getUint16(6,true);h=view.getUint16(8,true);mime="image/gif";
 }else if(/\.webp$/i.test(name)&&raw.startsWith("RIFF")&&raw.slice(8,15)==="WEBPVP8"){
  const kind=raw[15];
  if(kind==="X"){w=1+(view.getUint32(24,true)&0xffffff);h=1+(view.getUint32(27,true)&0xffffff);}
  if(kind==="L"){const size=view.getUint32(21,true);w=1+(size&16383);h=1+((size>>>14)&16383);}
  if(kind===" "){w=view.getUint16(26,true)&16383;h=view.getUint16(28,true)&16383;}
  mime="image/webp";
 }else if(/\.jpe?g$/i.test(name)&&raw.startsWith("\xff\xd8\xff")){
  for(let i=2;i+9<bytes.length&&bytes[i]===255;){
   const tag=bytes[i+1],size=view.getUint16(i+2);
   if([192,193,194].includes(tag)){w=view.getUint16(i+7);h=view.getUint16(i+5);break;}
   if(size<2||tag===218)break;
   i+=size+2;
  }
  mime="image/jpeg";
 }
 if(!w||!h||w>4096||h>4096)throw Error("invalid_argument");
 const bitmap=await createImageBitmap(new Blob([bytes],{type:mime}));
 try{
  if(!bitmap.width||!bitmap.height||Math.max(bitmap.width,bitmap.height)>4096)throw Error("invalid_argument");
  const canvas=document.createElement("canvas");
  for(const size of [128,96,64,48,32]){
   canvas.width=canvas.height=size;
   const scale=size/Math.max(bitmap.width,bitmap.height);
   const width=Math.max(1,Math.floor(bitmap.width*scale)),height=Math.max(1,Math.floor(bitmap.height*scale));
   canvas.getContext("2d").drawImage(bitmap,Math.floor((size-width)/2),Math.floor((size-height)/2),width,height);
   const pngBase64=canvas.toDataURL("image/png").split(",")[1];
   if(pngBase64&&pngBase64.length<=10924&&atob(pngBase64).length<=8192){
    const digest=await crypto.subtle.digest("SHA-256",Uint8Array.from(atob(pngBase64),c=>c.charCodeAt(0)));
    const contentHash=Array.from(new Uint8Array(digest),c=>c.toString(16).padStart(2,"0")).join("");
    return JSON.stringify({pngBase64,contentHash});
   }
  }
  throw Error("too_large");
 }finally{bitmap.close();}
}
export async function createHost(player) {
  let startupFailure;
  try {
    await ensureClient();
  } catch (error) {
    startupFailure=error;
  }
  let pendingLink,gesture=0,used=0;
  const ready=()=>document.visibilityState==="visible"&&document.hasFocus()&&navigator.userActivation?.isActive;
  const capture=event=>{if(event.isTrusted){gesture++;pendingLink=undefined;}};
  if(typeof window!=="undefined")for(const type of ["pointerup","keydown"])window.addEventListener(type,capture,true);
  coarse?.addEventListener?.("change",event=>player.hostEvent("input.coarse",event.matches));
  let guard=false,unwinding=false;
  const mark=()=>history.pushState({reeflatMobile:true},"");
  if(mobile)window.addEventListener("popstate",()=>{
    if(unwinding){unwinding=false;if(guard)mark();return;}
    if(!guard||history.state?.reeflatMobile)return;
    mark();
    player.hostEvent("back");
  });
  return { async call(name, packet) {
    if(name==="window.retire"){
      if(packet===true)window.addEventListener("beforeunload",protectDraft);
      else if(packet===false)window.removeEventListener("beforeunload",protectDraft);
      else throw Error("invalid_argument");
      return true;
    }
    if(name==="lifecycle.startup"){
      setTimeout(()=>location.reload(),500);
      return true;
    }
    if(name==="attachment.preview")return JSON.stringify(await attachmentRequest("preview",packet,"application/json"));
    if(name==="attachment.paste"){
      const {contentBase64,upload,size,offset}=JSON.parse(packet);
      if(typeof contentBase64!=="string"||!contentBase64||contentBase64.length>699052)throw Error("invalid_attachment");
      const bytes=Uint8Array.from(atob(contentBase64),c=>c.charCodeAt(0));
      return JSON.stringify(await attachmentRequest("paste",bytes,"application/octet-stream",[upload,size,offset].join(":")));
    }
    if(name==="attachment.pick")return chooseAttachments();
    if(name==="document.pick")return chooseAttachments("document");
    if(name==="extension.upload")return chooseAttachments("extension");
    if(name==="difference.upload")return chooseAttachments("difference");
    if(name==="application.save"){
      const {kind,id,ticket}=JSON.parse(packet);
      if(kind==="difference")return saveAuthorized(JSON.stringify({kind,ticket:id,name:id+".zip"}));
      return ticket?saveAuthorized(packet):downloadAttachment(packet);
    }
    if(name==="navigation.guard"){
      guard=mobile&&packet===true;
      if(!unwinding){
        if(guard&&!history.state?.reeflatMobile)mark();
        if(!guard&&history.state?.reeflatMobile){unwinding=true;history.back();}
      }
      return true;
    }
    if(name==="cancel"){searches.get(packet)?.abort();return true;}
    if(name==="launcher.icon")return launcherIcon(packet);
    if(name==="launcher.link"){
      const ticket=pendingLink;
      pendingLink=undefined;
      const {uri,surfaceId}=JSON.parse(packet);
      if(!ticket||!ticket.client||ticket.client!==client||ticket.uri!==uri||surfaceId!==ticket.surfaceId||!ready()||ticket.gesture!==gesture||typeof uri!=="string"||!/^https?:\/\/[^/\\\s?#]/i.test(uri)||/[\\\s\u0000-\u001f]|%(?![a-f0-9]{2})/i.test(uri))throw Error("forbidden");
      const url=new URL(uri);
      if(!url.hostname||url.username||url.password||url.port==="0")throw Error("forbidden");
      window.open(url.href,"_blank","noopener,noreferrer");
      return "true";
    }
    if(name==="api.docs"){
      if(!navigator.userActivation?.isActive)throw Error("forbidden");
      window.open("/api/docs/","_blank","noopener,noreferrer");
      return "true";
    }
    if(name==="application.diagnostics"){
const ua=navigator.userAgent;
const browser=ua.match(/(Edg|Firefox|Chrome|Version)\/(\d{1,6}(?:\.\d{1,8}){0,3})\b/);
const system=["Android","Windows","iPhone","iPad","Macintosh","Linux"].find(label=>ua.includes(label));
return JSON.stringify({system,runtime:browser?browser[1]+" "+browser[2]:undefined});
}
if(name==="application.licenses"){
const read=async file=>{
const response=await fetch("/licenses/"+file,{redirect:"error",credentials:"omit"});
if(!response.ok)throw Error("unavailable");
return response.text();
};
let files;
try{files=JSON.parse(await read("index.json"));}
catch{
const bundled=await fetch("/assets/_reeflat-licenses.json",{redirect:"error",credentials:"omit"});
if(!bundled.ok)throw Error("unavailable");
return bundled.text();
}
if(!Array.isArray(files)||files.length>64||!files.every(file=>typeof file==="string"&&/^[a-z0-9_-][a-z0-9._-]{0,127}$/i.test(file)))throw Error("unavailable");
return JSON.stringify(await Promise.all(files.map(async file=>[file,await read(file)])));
}
if(name==="application.link"){
      const key=JSON.parse(packet).key;
      if(!["issues","repository","releases"].includes(key)||!navigator.userActivation?.isActive)throw Error("forbidden");
      window.open("https://github.com/Glaube-TY/Reeflat"+(key==="repository"?"":"/"+key),"_blank","noopener,noreferrer");
      return "true";
    }
    if (name === "ready") {
      if(startupFailure){
        const error=startupFailure;
        startupFailure=undefined;
        throw error;
      }
      await ensureClient();
      const language = localStorage.getItem("reeflat.language");
      return JSON.stringify({browser:true,mobile,coarse:coarse?.matches,theme,origin:location.origin,port:location.port||(location.protocol==="https:"?"443":"80"),language:language==="zh"||language==="en"?language:"system",
        systemLanguage:navigator.language,mode:localAppearance(),safe,safeMode});
    }
    if (name === "appearance.preference") {
      if (typeof packet !== "string" || packet.length > 128) throw new Error("invalid_argument");
      const preference = JSON.parse(packet);
      if (!preference || Object.keys(preference).length !== 2) throw new Error("invalid_argument");
      const {key,value} = preference;
      const storageKey = key === "language" && ["system","zh","en"].includes(value) ? "reeflat.language"
        : key === "reeflat.appearanceMode" && ["system","light","dark"].includes(value) ? key : undefined;
      if (!storageKey) throw new Error("invalid_argument");
      localStorage.setItem(storageKey,value);
      return localStorage.getItem(storageKey);
    }
    if (name === "claimToast") return claimToast(packet);
    if (name !== "command" || typeof packet !== "string") throw new Error("forbidden");
    await ensureClient();
    const headers={Authorization:"Bearer "+sessionStorage.getItem(sessionKey),"Content-Type":"application/json","X-Reeflat-View-Client":client,"X-Reeflat-Context":context};
    const {operationId,id,input}=JSON.parse(packet);
    if(["platform.extensions.trust.set","platform.extensions.rescue","platform.plugins.inspect","platform.plugins.install","platform.marketplace.install","platform.plugins.enable","platform.plugins.uninstall"].includes(operationId))await authorizeExtension(headers);
    const issue=operationId==="platform.views.invoke"&&input?.operationId==="launcher/launch"&&ready()&&gesture!==used?{client,surfaceId:input.surfaceId,gesture}:undefined;
    if(issue)used=gesture;
    if(operationId==="platform.views.close"||issue)pendingLink=undefined;
    const abort=operationId==="platform.search.query"||operationId==="platform.workspaces.layout.read"?new AbortController():undefined;
    if(abort)searches.set(id,abort);
    let response;
    try{response=await fetch("/api/broker",{method:"POST",redirect:"error",credentials:"omit",cache:"no-store",headers,body:packet,signal:abort?.signal});}
    finally{if(abort)searches.delete(id);}
    if (response.status === 401 && client===headers["X-Reeflat-View-Client"] && headers.Authorization==="Bearer "+sessionStorage.getItem(sessionKey)) {
      client = undefined;
      sessionStorage.removeItem(sessionKey);
      location.reload();
    }
    if (response.status === 410 && client===headers["X-Reeflat-View-Client"]) client = undefined;
    if (!response.ok) throw new Error("capability_unavailable");
    const raw=await response.text();
    if(issue&&issue.gesture===gesture&&client===issue.client&&ready()){
      const reply=JSON.parse(raw);
      if(reply.ok&&reply.id===id&&reply.result?.state==="client-required"){
        pendingLink={...issue,uri:reply.result.uri};
      }
    }
    return raw;
  }};
}
