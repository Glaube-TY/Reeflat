import {readFile,stat} from "fs/promises";
import {Clipboard,Text,View,cleanup,platform,signal,type Modifiers,type ViewProps} from "nsh";
import {appearanceTokens as theme} from "./native-appearance";
import {feedback} from "./Notifications";
import type {Language} from "./language";

type Drop=Parameters<NonNullable<ViewProps["onFileDrop"]>>[0];
type Intent="copy"|"move"|"link"|"blocked";
const inlineBudget=48*1024*1024;

export function fileIntent(writable:boolean,keys?:Modifiers):Intent{
 if(!writable)return "blocked";
 if(keys?.alt||keys?.platform||keys?.altGraph||keys?.control&&keys.shift)return "link";
 return keys?.shift?"move":"copy";
}

function hint(intent:Intent,locale:Language){
 const zh=locale==="zh";
 switch(intent){
  case "copy":return zh?"复制为附件":"Copy as attachment";
  case "move":return zh?"无法移动原件，松开 Shift 可复制":"Release Shift to copy instead of moving";
  case "link":return zh?"不支持链接，请松开修饰键后复制":"Release modifier keys to copy instead of linking";
  case "blocked":return zh?"此处暂时无法添加附件":"Attachments unavailable here";
 }
}

async function grantedFile(uri:string){
 const address=new URL(uri);
 if(address.protocol!=="file:"||address.hostname||address.search||address.hash||!/^\/[a-z]:\//i.test(address.pathname))return;
 const path=decodeURIComponent(address.pathname.slice(1)).replaceAll("/","\\"),name=path.split("\\").at(-1);
 if(!name||path.slice(2).includes(":")||path.includes("\0"))return;
 const info=await stat(path);
 if(!info.isFile()||!info.size||info.size>512*1024)return;
 const bytes=await readFile(path);
 if(bytes.length!==info.size)return;
 return new File([bytes],name);
}

export function fileDropTarget(locale:()=>Language,writable:()=>boolean,receive:(files:File[],pick:boolean)=>void,scope?:()=>unknown){
 let alive=true;
 cleanup(()=>{alive=false;});
 const hovering=signal<Modifiers|null|undefined>(undefined);
 const intent=()=>fileIntent(writable(),hovering()??undefined);
 const events:Pick<ViewProps,"onFileDragEnter"|"onFileDragOver"|"onFileDragLeave"|"onFileDrop">={
  onFileDragEnter:()=>hovering.set(null),
  onFileDragOver:({modifiers})=>hovering.set(modifiers),
  onFileDragLeave:()=>hovering.set(undefined),
  onFileDrop:(event:Drop)=>{
   hovering.set(undefined);
   const requested=fileIntent(writable(),event.modifiers);
   if(requested!=="copy"){
    feedback.show(hint(requested,locale()),{key:"file-drop",tone:"warning"});return;
   }
   if(!event.files.length){
    if(event.uris.length&&!event.links.length){
     if(platform.os==="windows"&&event.uris.length===1){
      const target=scope?.();
      void grantedFile(event.uris[0]).catch(()=>undefined).then(file=>{
       if(alive&&writable()&&target===scope?.())receive(file?[file]:[],!file);
      });
     }else receive([],true);
    }
    else if(event.links.length)feedback.show(hint("link",locale()),{key:"file-drop",tone:"warning"});
    return;
   }
   const files=event.files.flatMap(item=>item.status==="read"&&item.file&&item.file.size>0&&(!item.size||item.size===item.file.size)?[item.file]:[]);
   if(files.length!==event.files.length||needsPicker(files))receive([],true);
   else receive(files,false);
  }
 };
 const overlay=()=>hovering()!==undefined&&<View class="absolute items-center justify-center" style={{pointerEvents:"none",top:0,left:0,right:0,bottom:0,borderRadius:8,borderWidth:2,borderColor:intent()==="copy"?theme().accent:theme().warning}}>
  <Text style={{paddingHorizontal:12,paddingVertical:7,borderRadius:8,fontSize:14,color:theme().text,backgroundColor:theme().surface}}>{hint(intent(),locale())}</Text>
 </View>;
 return {events,overlay};
}

export function needsPicker(files:File[]){
 return files.some(file=>file.size>inlineBudget);
}

export async function clipboardPicture(){
 const image=await Clipboard.readImage();
 if(!image)return;
 const {width,height}=image.size;
 const match=/^data:image\/(png|jpeg|gif|webp);base64,/.exec(image.url);
 if(!match||!Number.isSafeInteger(width)||!Number.isSafeInteger(height)||width<1||height<1||width>8192||height>8192||width*height>16777216||image.url.length-match[0].length>inlineBudget*4/3)throw Error("invalid_attachment");
 const body=await (await fetch(image.url)).blob();
 if(!body.size||body.size>inlineBudget||body.type!=="image/"+match[1])throw Error("invalid_attachment");
 return new File([body],"image."+match[1],{type:body.type});
}
