import {host,platform,signal,Picker} from "nsh";
import {assetDataURL,type AttachmentSelection,type AssetRuntime,type PasteReply} from "../../sdk/plugin/assets-client";
import {native} from "./SettingsControls";
import {allocate,invoke,type Sidebar} from "./workbench";

export {allocate};
export const assetRuntime:AssetRuntime={
 allocateId:allocate,
 async preview(ticket,image){
  const {contentBase64}=await attachmentAction<{contentBase64:string}>("attachment.preview",{ticket,image});
  return Uint8Array.from(atob(contentBase64),c=>c.charCodeAt(0));
 },
 paste:(bytes,part)=>attachmentAction<PasteReply>("attachment.paste",{...part,contentBase64:base64(bytes)})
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
async function attachmentAction<T>(action:string,input:unknown){
 return JSON.parse(await host.call<string>(action,JSON.stringify(input),{timeout:0})) as T;
}
export function validAttachmentLength(bytes:unknown):bytes is string{
 return typeof bytes==="string"&&/^[1-9][0-9]{0,18}$/.test(bytes)&&(bytes.length<19||bytes<="9223372036854775807");
}
export function formatCapacity(bytes:string|number){
 const units=["B","KiB","MiB","GiB","TiB","PiB","EiB"];
 let value=Number(bytes),index=0;
 while(value>=1024&&index<units.length-1){value/=1024;index++;}
 return value.toFixed(index?1:0)+" "+units[index];
}
export class InsufficientSpace extends Error {}
export type StagedDocument={requestId:string;fileId:string;title:string;contentHash:string;totalBytes:string|number;revision:number};
export async function pickDocument(){
 const selected=await attachmentAction<false|StagedDocument|{error:string}>("document.pick",{});
 if(!selected)return;
 if("error" in selected)throw Error(selected.error);
 return selected;
}
export async function pickAttachments(locale:"zh"|"en"){
 const result=await attachmentAction<false|AttachmentSelection|AttachmentSelection[]>("attachment.pick",{});
 const files=result?Array.isArray(result)?result:[result]:[];
 for(const file of files){
  if("required" in file&&"available" in file){
   const required=formatCapacity(String(file.required)),available=formatCapacity(String(file.available));
   throw new InsufficientSpace(locale==="zh"?"需要 "+required+"，可用 "+available:"Required "+required+", available "+available);
  }
  if(!file.ticket||!file.hash||!file.name||!validAttachmentLength(file.size))throw Error("invalid_attachment");
 }
 return files;
}
export async function openAttachment(name:string,grant:Promise<{ticket:string}>){
 const {ticket}=await grant;
 return attachmentAction<boolean>("attachment.open",{ticket,name:safeAttachmentName(name)});
}
export async function exportAttachment(name:string,grant:Promise<{ticket:string}>){
 const {ticket}=await grant;
 return attachmentAction<boolean|"started">("application.save",{kind:"attachment",ticket,name:safeAttachmentName(name)});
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
