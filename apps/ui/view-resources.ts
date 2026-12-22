import {host,platform,signal,Picker} from "nsh";
import {assetDataURL,type AssetRuntime} from "../../sdk/plugin/assets-client";
import {native} from "./SettingsControls";
import {allocate,invoke,type Sidebar} from "./workbench";

export {allocate};
export const assetRuntime:AssetRuntime={
 allocateId:allocate,
 sha256:platform.os==="windows"?bytes=>native<string>("attachment.digest",{contentBase64:base64(bytes)}):undefined
};
const base64=(bytes:Uint8Array)=>assetDataURL(bytes,"application/octet-stream").split(",")[1];
export function safeAttachmentName(name:string){
 const clean=name.replace(/[<>:"/\\|?*\u0000-\u001f\u007f-\u009f]/g,"-").trim().replace(/\.{2,}/g,"-").slice(0,100).replace(/[\uD800-\uDBFF]$/,"").replace(/[. ]+$/,"")||"attachment";
 return /^(con|prn|aux|nul|conin\$|conout\$|(?:com|lpt)[0-9¹²³]) *(\.|$)/i.test(clean)?"_"+clean:clean;
}
export function saveAttachment(name:string,bytes:Uint8Array){
 const action="application.save",input={kind:"attachment",name:safeAttachmentName(name),contentBase64:base64(bytes)};
 if(platform.os!=="windows")return native<boolean|"started">(action,input);
 return host.call<string>(action,JSON.stringify(input),{timeout:0}).then(answer=>JSON.parse(answer) as boolean);
}
type LauncherIcon={pngBase64:string;contentHash:string};
type IconHead={revision:number;contentHash:string;deleted:boolean};
export async function storeLauncherIcon(session:Pick<import("./view-host").ViewSession,"operation">,id:string,icon:LauncherIcon,expectedRevision:number){
 const head=await session.operation<IconHead|null>("icon-file",{id});
 if((head?.revision??0)!==expectedRevision)throw Error("conflict");
 if(head&&!head.deleted){
  if(head.contentHash===icon.contentHash)return "reused";
  if(platform.os==="web"){
   const previous=await session.operation<{pngBase64:string}>("icon",{source:"custom",id});
   const normalized=await native<LauncherIcon>("launcher.icon",{name:"icon.png",contentBase64:previous.pngBase64});
   if(normalized.contentHash===icon.contentHash)return "reused";
  }
 }
 await session.operation("set-icon",{id,pngBase64:icon.pngBase64,expectedRevision});
 return "saved";
}
export async function pickLauncherIcon(){
 const [picked]=await Picker.pickFiles({multiple:false,maxSize:1048576});
 if(!picked)return;
 if(!picked.file)throw Error("picker_required");
 const bytes=new Uint8Array(await picked.file.arrayBuffer());
 if(!bytes.length||bytes.length>1048576)throw Error("invalid_argument");
 return native<LauncherIcon>("launcher.icon",{name:picked.name,contentBase64:base64(bytes)});
}
export async function pickAttachments(){
 const selected=await Picker.pickFiles({multiple:true,maxSize:1048576});
 return selected.map(item=>{if(!item.file)throw Error("picker_required");return item.file;});
}
export function sideWidth(key:string,initial:number,min:number,max:number,ratio:number,container:()=>number){
 const clamp=(n:number)=>Math.max(min,Math.min(max,n)),size=signal(initial);
 let current:Sidebar|undefined;
 async function read(){
  current=await invoke<Sidebar>("platform.ui.sidebars.read");
  size.set(clamp(current.widths[key]??initial));
 }
 void read().catch(()=>{});
 async function commit(width:number){
  try{
   current??=await invoke<Sidebar>("platform.ui.sidebars.read");
   current=await invoke<Sidebar>("platform.ui.sidebars.write",{key,state:current.state,width:clamp(Math.round(width))});
  }catch{await read().catch(()=>{});}
 }
 return {width:()=>Math.min(size(),Math.floor(container()*ratio)),resize:(n:number)=>size.set(clamp(n)),commit};
}
