import {signal} from "nsh";
import {invoke as request} from "./workbench";
import {icons} from "./icons";
import {light} from "./kestrel";
import {defaultTheme,type IconAsset,type Mode,type ThemePackage} from "./appearance";

type Token=keyof typeof light;
type Icon=keyof typeof icons;
type Command=(operation:string,input:Record<string,unknown>)=>Promise<{ok:boolean;result?:unknown;code?:string}>;
interface ThemeRow {
 key:string;context:string;installationId:string;revision:number;
 installed:boolean;enabled:boolean;registered:boolean;available?:boolean;issue?:string;syncError?:string;
 appearance?:{entry?:string;resources:string[];icons:Partial<Record<Icon,string>>};
}
async function invoke(operation:string,input:Record<string,unknown>){
 try{return {ok:true,result:await request(operation,input)};}
 catch(error){return {ok:false,code:error instanceof Error?error.message:"unknown"};}
}
function availableStyle(source:string,mode:Mode,system:"light"|"dark"){
 if(source.length>262144)throw Error("appearance_budget");
 const input=source.replace(/\/\*[\s\S]*?\*\//g,"");
 if(/@import\b/i.test(input))throw Error("invalid_appearance");
 const values:Partial<Record<Token,string>>={};
 function read(block:string,enabled:boolean,level=0){
  let cursor=0,count=0;
  while(cursor<block.length){
   const opening=block.indexOf("{",cursor);
   if(opening<0){if(block.slice(cursor).trim())throw Error("invalid_appearance");break;}
   const selector=block.slice(cursor,opening).trim();
   let depth=1,closing=opening+1;
   for(;closing<block.length&&depth;closing++){
    if(block[closing]==="{")depth++;
    if(block[closing]==="}")depth--;
   }
   if(depth||!selector||++count>512)throw Error("invalid_appearance");
   const body=block.slice(opening+1,closing-1);
   const media=/^@media\s*\(\s*prefers-color-scheme\s*:\s*(light|dark)\s*\)$/.exec(selector);
   if(media&&level===0)read(body,enabled&&media[1]===system,level+1);
   else if(enabled&&selector.split(",").some(entry=>{
    const target=entry.trim(),active=mode==="system"?system:mode;
    return target===":root"||target===":where(:root)"||target===":root[data-rf-mode="+active+"]"
      ||target===":where(:root[data-rf-mode="+active+"])"
      ||active!=="light"&&target===":where(:root:not([data-rf-mode=light]))";
   })){
    for(const declaration of body.split(";")){
     const token=/^\s*--rf-([\w-]+)\s*:\s*([^{}]+?)\s*$/.exec(declaration);
     if(token&&Object.hasOwn(light,token[1]))values[token[1] as Token]=token[2];
    }
   }
   cursor=closing;
  }
 }
 read(input,true);
 return values;
}
function pictureMatches(mime:string, bytes:Uint8Array) {
  const header = String.fromCharCode(...bytes.slice(0,12));
  if (mime === "image/png") return header.startsWith("\x89PNG\r\n\x1a\n");
  if (mime === "image/jpeg") return header.startsWith("\xff\xd8\xff");
  if (mime === "image/webp") return header.startsWith("RIFF") && header.endsWith("WEBP");
  if (mime !== "image/svg+xml") return false;
  const svg = new TextDecoder("utf-8",{fatal:true}).decode(bytes).trim();
  return /^(?:<\?xml[^>]*>\s*)?<svg\b/i.test(svg) && /(?:<\/svg>|\/>)$/i.test(svg)
    && !/<!|<script|foreignobject|javascript:|\bhref\s*=|\bon\w+\s*=|url\s*\(|@import/i.test(svg);
}
const rangeSize=192*1024;
type Binding=Pick<ThemeRow,"context"|"key"|"installationId"|"revision">;
type Part={mime:string;base64:string;totalBytes:number;sha256:string};
function resourceReader(binding:Binding,current:()=>boolean,command:Command){
 const {context,key,installationId,revision:installationRevision}=binding;
 return async (path:string,offset:number,length:number)=>{
  if(!current())throw Error("appearance_cancelled");
  const reply=await command("platform.plugins.resources.read",{context,key,installationId,installationRevision,path,offset,length});
  if(!current()||!reply.ok&&["forbidden","conflict","access_denied","revision_conflict"].includes(reply.code??""))throw Error("appearance_cancelled");
  const part=reply.result as Part|undefined;
  if(!reply.ok||!part||typeof part.mime!=="string"||typeof part.base64!=="string"||
     !Number.isSafeInteger(part.totalBytes)||part.totalBytes<=offset||!/^[a-f0-9]{64}$/.test(part.sha256))throw Error("appearance_unavailable");
  const count=Math.min(length,part.totalBytes-offset);
  if(part.base64.length!==Math.ceil(count/3)*4||atob(part.base64).length!==count)throw Error("invalid_appearance");
  return part;
 };
}
type Read=ReturnType<typeof resourceReader>;
async function readContent(read:Read,path:string,first:Part){
 const parts=[first.base64];
 for(let offset=first.base64?rangeSize:0;offset<first.totalBytes;offset+=rangeSize){
  const part=await read(path,offset,rangeSize);
  if(part.totalBytes!==first.totalBytes||part.sha256!==first.sha256||part.mime!==first.mime)throw Error("appearance_cancelled");
  parts.push(part.base64);
 }
 return parts.join("");
}
function bytes(base64:string){
 return Uint8Array.from(atob(base64),letter=>letter.charCodeAt(0));
}
async function image(read:Read,path:string,info:Part):Promise<IconAsset>{
 if(info.totalBytes>(info.mime==="image/svg+xml"?4<<20:16<<20)||!/^image\/(png|jpeg|webp|svg\+xml)$/.test(info.mime))throw Error("invalid_appearance");
 const encoded=await readContent(read,path,info);
 if(!pictureMatches(info.mime,bytes(info.mime==="image/svg+xml"?encoded:encoded.slice(0,16))))throw Error("invalid_appearance");
 return {url:"data:"+info.mime+";base64,"+encoded} as IconAsset;
}
export async function readAppIcon(binding:Binding,path:string,current:()=>boolean){
 const read=resourceReader(binding,current,invoke);
 const first=await read(path,0,rangeSize);
 if(first.totalBytes>256*1024)throw Error("invalid_appearance");
 return image(read,path,first);
}
export function installedTheme(row:ThemeRow,command:Command=invoke):ThemePackage{
 return {...row,revision:String(row.revision),issue:row.issue??row.syncError,async load(mode="system",system="light",current=()=>true,revoke=()=>{}){
  const definition=row.appearance;
  if(!definition)throw Error("appearance_unavailable");
  const declared=new Set(definition.resources);
  const read=resourceReader(row,current,command);
  let style:Partial<Record<Token,string>>|undefined;
  if(definition.entry){
   const path=definition.entry;
   if(!declared.has(path))throw Error("appearance_unavailable");
   const first=await read(path,0,rangeSize);
   if(first.mime!=="text/css"||first.totalBytes>1<<20)throw Error("invalid_appearance");
   style=availableStyle(new TextDecoder("utf-8",{fatal:true}).decode(bytes(await readContent(read,path,first))),mode,system);
  }
  const assets:Partial<Record<Icon,IconAsset>>={};
  const shared=new Map<string,Promise<IconAsset>>();
  const paths=new Map<string,()=>IconAsset|undefined>();
  async function resolve(path:string){
   const info=await read(path,0,0);
   const identity=info.sha256+":"+info.mime+":"+info.totalBytes;
   let pending=shared.get(identity);
   if(!pending){
    pending=image(read,path,info);
    shared.set(identity,pending);
   }
   return pending;
  }
  function lookup(path:string){
   const asset=signal<IconAsset|undefined>(undefined);
   let requested=false;
   return ()=>{
    if(!current())return;
    if(!requested){
     requested=true;
     void resolve(path).then(value=>{if(current())asset.set(value);}).catch(error=>{
      if(current()&&error instanceof Error&&error.message==="appearance_cancelled")revoke();
     });
    }
    return asset();
   };
  }
  for(const [name,path] of Object.entries(definition.icons)){
   if(!Object.hasOwn(icons,name)||typeof path!=="string"||!declared.has(path))continue;
   if(!paths.has(path))paths.set(path,lookup(path));
   Object.defineProperty(assets,name,{enumerable:true,get:paths.get(path)!});
  }
  const probe=paths.keys().next().value;
  if(probe)try{await read(probe,0,0);}
  catch(error){if(!current()||error instanceof Error&&error.message==="appearance_cancelled")throw error;}
  return {style,icons:assets};
 }};
}
export async function listThemes(command:Command=invoke,current:()=>boolean=()=>true,key?:string){
 const packages:ThemePackage[]=[];
 let cursor:string|undefined;
 const cursors=new Set<string>();
 do{
  if(!current())throw Error("appearance_cancelled");
  const result=await command("platform.plugins.list",{kind:"theme",limit:16,key,...(cursor?{cursor}:{})});
  const page=result.result as {items:ThemeRow[];nextCursor?:string}|undefined;
  if(!result.ok||!page||!Array.isArray(page.items))throw Error("appearance_unavailable");
  for(const row of page.items)packages.push(installedTheme(row,command));
  if(key&&page.nextCursor||page.nextCursor&&(cursors.has(page.nextCursor)||!page.items.length))throw Error("appearance_budget");
  cursor=page.nextCursor||undefined;
  if(cursor)cursors.add(cursor);
 }while(cursor);
 return packages;
}

export function themeDirectory(publish:(rows:ThemePackage[])=>void,command:Command=invoke){
 let generation=0,identity="",loaded="",cached:ThemePackage[]=[];
 return async (context:string,key:string|undefined,revision:string,allowed:boolean,visible=true)=>{
  const wanted=allowed&&context&&key&&key!==defaultTheme?JSON.stringify([context,key,revision]):"";
  const directory=wanted?JSON.stringify([context,revision]):"";
  const next=visible?wanted:"";
  if(loaded&&loaded!==directory){
   loaded="";cached=[];
   publish([]);
  }
  if(identity===next)return;
  identity=next;
  const ticket=++generation;
  if(!next||loaded===directory&&cached.some(row=>row.key===key))return;
  const current=()=>ticket===generation;
  try{
   const rows=await listThemes(command,current,key);
   if(!current())return;
   if(rows.some(row=>row.context!==context))throw Error("appearance_context");
   loaded=directory;
   cached=rows;publish(rows);
  }catch{
   if(current())identity="";
  }
 };
}
