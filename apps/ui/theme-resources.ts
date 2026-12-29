import {host} from "nsh";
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
 return JSON.parse(await host.call<string>("command",JSON.stringify({format:1,id:"appearance",operationId:operation,input})));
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
export function installedTheme(row:ThemeRow,command:Command=invoke):ThemePackage{
 return {...row,revision:String(row.revision),issue:row.issue??row.syncError,async load(mode="system",system="light",current=()=>true){
  const definition=row.appearance;
  if(!definition||definition.resources.length>256)throw Error("appearance_unavailable");
  const assets:Partial<Record<Icon,IconAsset>>={};
  let total=0;
  async function resource(path:string){
   if(!current())throw Error("appearance_cancelled");
   if(!definition?.resources.includes(path))throw Error("appearance_unavailable");
   const reply=await command("platform.plugins.resources.read",{context:row.context,key:row.key,
      installationId:row.installationId,installationRevision:row.revision,path});
   if(!current())throw Error("appearance_cancelled");
   const result=reply.result as {mime:string;base64:string}|undefined;
   if(!reply.ok&&["forbidden","conflict","access_denied","revision_conflict"].includes(reply.code??""))throw Error("appearance_cancelled");
   if(!reply.ok||!result||typeof result.base64!=="string"||result.base64.length>5592408)throw Error("appearance_unavailable");
   const bytes=Uint8Array.from(atob(result.base64),letter=>letter.charCodeAt(0));
   total+=bytes.length;if(total>4*1024*1024)throw Error("appearance_budget");
   return {...result,bytes};
  }
  let style:Partial<Record<Token,string>>|undefined;
  if(definition.entry){
   const content=await resource(definition.entry);
   if(content.mime!=="text/css")throw Error("invalid_appearance");
   style=availableStyle(new TextDecoder("utf-8",{fatal:true}).decode(content.bytes),mode,system);
  }
  for(const [name,path] of Object.entries(definition.icons)){
   if(!Object.hasOwn(icons,name)||typeof path!=="string")continue;
   try{
    const picture=await resource(path);
    if(!pictureMatches(picture.mime,picture.bytes))continue;
    assets[name as Icon]={url:"data:"+picture.mime+";base64,"+picture.base64} as IconAsset;
   }catch(error){if(!current()||(error instanceof Error&&["appearance_budget","appearance_cancelled"].includes(error.message)))throw error;}
  }
  return {style,icons:assets};
 }};
}
export async function listThemes(command:Command=invoke,current:()=>boolean=()=>true){
 const packages:ThemePackage[]=[];
 let cursor:string|undefined;
 const cursors=new Set<string>();
 do{
  if(!current())throw Error("appearance_cancelled");
  const result=await command("platform.plugins.list",{kind:"theme",limit:16,...(cursor?{cursor}:{})});
  const page=result.result as {items:ThemeRow[];nextCursor?:string}|undefined;
  if(!result.ok||!page||!Array.isArray(page.items))throw Error("appearance_unavailable");
  for(const row of page.items)packages.push(installedTheme(row,command));
  if(packages.length>256||page.nextCursor&&(cursors.has(page.nextCursor)||!page.items.length))throw Error("appearance_budget");
  cursor=page.nextCursor||undefined;
  if(cursor)cursors.add(cursor);
 }while(cursor);
 return packages;
}

export function themeDirectory(publish:(rows:ThemePackage[])=>void,command:Command=invoke){
 let generation=0,identity="",loaded="";
 return async (context:string,key:string|undefined,revision:string,allowed:boolean,visible=true)=>{
  const wanted=allowed&&context&&key&&key!==defaultTheme?JSON.stringify([context,key,revision]):"";
  const directory=wanted?JSON.stringify([context,revision]):"";
  const next=visible?wanted:"";
  if(loaded&&loaded!==directory){
   loaded="";
   publish([]);
  }
  if(identity===next)return;
  identity=next;
  const ticket=++generation;
  if(!next||loaded===directory)return;
  const current=()=>ticket===generation;
  try{
   const rows=await listThemes(command,current);
   if(!current())return;
   if(rows.some(row=>row.context!==context))throw Error("appearance_context");
   loaded=directory;
   publish(rows);
  }catch{
   if(current())identity="";
  }
 };
}
