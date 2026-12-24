import {cleanup,effect,signal} from "nsh";
export function coldIndicator(waiting:()=>boolean){
 const delayed=signal(false);
 effect(()=>{
  if(!waiting()){delayed.set(false);return;}
  const timer=setTimeout(()=>delayed.set(true),180);
  cleanup(()=>clearTimeout(timer));
 });
 return delayed;
}
export function paletteColors(palette:string){
 return [...new Set(palette.trim().split(/\s+/).filter(value=>/^#[\da-f]{6}$/i.test(value)).map(value=>value.toLowerCase()).slice(0,16))];
}
export type ResourceDisplay={sort:"default"|"name"|"type";descending:boolean;iconSize:"small"|"medium"|"large";flow:"row"|"column"};
export function resourceDisplay(input:Partial<ResourceDisplay>={}):ResourceDisplay{
 const display={sort:"default",descending:false,iconSize:"medium",flow:"row",...input} as ResourceDisplay;
 if(!["default","name","type"].includes(display.sort)||!["small","medium","large"].includes(display.iconSize)||
    !["row","column"].includes(display.flow)||typeof display.descending!=="boolean")throw Error("invalid_resource_display");
 return display;
}
export function resourceTile(size:number,spacing:number,caption:number){
 return {width:size+spacing*14,height:size+spacing*4+caption*3+2};
}
export const resourceIconPixels=(size:number,density:number)=>[16,24,32,48,64,96,128,192,256].find(value=>value>=size*density)??256;
export function resourceImage(value:unknown){
 if(value===null)return null;
 if(typeof value!=="object"||!value||!("pngBase64" in value)||typeof value.pngBase64!=="string"||value.pngBase64.length>10924||value.pngBase64.length%4||!/^iVBORw0KGgo[A-Za-z0-9+/]*={0,2}$/.test(value.pngBase64))throw Error("invalid_resource_icon");
 return "data:image/png;base64,"+value.pngBase64;
}
export function sidebarSize(name:string,container:number,min=120,max=600,edge:"start"|"end"="end"){
 if(!/^[a-z][a-z0-9-]{0,40}-(sidebar|nav)$/.test(name)||![min,max,container].every(Number.isFinite)||min<48||max<min||max>960||!(edge==="start"||edge==="end"))throw Error("invalid_sidebar");
 const upper=Math.max(48,Math.min(max,container*.55)),lower=Math.min(min,upper),sign=edge==="start"?-1:1;
 const clamp=(width:number)=>Math.round(Math.max(lower,Math.min(upper,width)));
 return {min:Math.round(lower),max:Math.round(upper),drag:(width:number,delta:number)=>clamp(width+sign*delta),
  key:(width:number,key:string,shift=false)=>key==="Home"?clamp(lower):key==="End"?clamp(upper):key==="ArrowLeft"?clamp(width-(shift?40:10)*sign):key==="ArrowRight"?clamp(width+(shift?40:10)*sign):undefined};
}
function rowIndex(offsets:readonly number[],position:number){
 let first=0,last=offsets.length-1;while(first<last){const middle=Math.floor((first+last)/2);if(offsets[middle+1]<=position)first=middle+1;else last=middle;}return first;
}
export function listWindow(keys:readonly string[],sizes:ReadonlyMap<string,number>,top:number,height:number){
 const offsets=[0];for(const key of keys)offsets.push(offsets[offsets.length-1]+(sizes.get(key)??44));
 const first=Math.max(0,rowIndex(offsets,top)-6),end=Math.min(keys.length,rowIndex(offsets,top+height)+7);
 return {first,end,top:offsets[first],bottom:offsets[keys.length]-offsets[end],offsets};
}
export function horizontalSwipe(report:(direction:"left"|"right")=>void,clock=Date.now){
 let origin:{id:number;x:number;y:number;dragged:boolean}|undefined,ignoreUntil=0;
 return {begin(id:number,x:number,y:number,width:number,available=true,interactive=false){origin=available&&!interactive&&x>=24&&width-x>=24?{id,x,y,dragged:false}:undefined;},
  move(id:number,x:number,y:number){if(!origin||origin.id!==id)return false;const dx=x-origin.x,dy=y-origin.y;if(!origin.dragged){if(Math.abs(dy)>12&&Math.abs(dy)>Math.abs(dx)){origin=undefined;return false;}if(Math.abs(dx)<=12||Math.abs(dx)<=Math.abs(dy)*1.4)return false;origin.dragged=true;}return true;},
  finish(id:number,x:number,cancelled=false){if(!origin||origin.id!==id)return;const prior=origin;origin=undefined;if(!prior.dragged)return;ignoreUntil=clock()+200;const dx=x-prior.x;if(!cancelled&&Math.abs(dx)>=58)report(dx>0?"right":"left");},
  suppress:()=>clock()<ignoreUntil};
}
export interface SummaryItem {id:string;title:string;detail?:string;due?:"today"|"overdue";icon?:string|null}
export interface SummaryPage {items:SummaryItem[];next?:()=>Promise<SummaryPage>}
export function revalidation(){
 let flight:Promise<void>|undefined,scope="",trailing:(()=>Promise<void>)|undefined;
 return (key:string,read:()=>Promise<void>)=>{
  if(flight&&key===scope){trailing=read;return flight;}
  scope=key;trailing=undefined;
  const drain=async()=>{
   let next:(()=>Promise<void>)|undefined=read;
   while(next){
    await next();
    if(flight!==pending)return;
    next=trailing;trailing=undefined;
   }
  };
  const pending:Promise<void>=drain().finally(()=>{if(flight===pending)flight=undefined;});
  flight=pending;
  return pending;
 };
}
export function summaryList(notify:()=>void,conflict?:(reason:unknown)=>boolean){
 const enqueue=revalidation();
 let first:()=>Promise<SummaryPage>;
 let epoch=0,scope="",rows:SummaryItem[]=[],next:SummaryPage["next"],phase:"idle"|"loading"|"ready"|"failed"="idle",paging=false;
 function state(){return {rows,more:!!next,phase,paging};}
 async function load(ticket:number,request:()=>Promise<SummaryPage>,append:boolean):Promise<void>{
  try{const page=await request();if(ticket!==epoch)return;
   const seen=new Set(append?rows.map(row=>row.id):[]);const incoming=page.items.filter(row=>{if(seen.has(row.id))return false;seen.add(row.id);return true;});
   rows=append?[...rows,...incoming]:incoming;next=page.next;phase="ready";
  }catch(reason){
   if(ticket!==epoch)return;
   if(append&&conflict?.(reason)){next=undefined;return await load(++epoch,first,false);}
   phase="failed";
  }finally{if(ticket===epoch){paging=false;notify();}}
 }
 return {state,async refresh(key:string,available:boolean,request:()=>Promise<SummaryPage>){
  first=request;
  const ticket=++epoch;
  if(scope!==key||!available){rows=[];next=undefined;phase="idle";notify();}
  scope=key;paging=false;
  if(!available)return;
  const limit=rows.length;
  await enqueue(key,async()=>{
   if(ticket!==epoch)return;
   const timer=setTimeout(()=>{if(ticket===epoch&&phase==="idle"){phase="loading";notify();}},180);
   try{await load(ticket,async()=>{
    const page=await request();
    while(ticket===epoch&&page.items.length<limit&&page.next){
     const more=await page.next();
     page.items.push(...more.items);page.next=more.next;
     if(!more.items.length)break;
    }
    return page;
   },false);}finally{clearTimeout(timer);}
  });
 },async more(){if(!next||paging)return;paging=true;notify();const ticket=epoch,request=next;await enqueue(scope,async()=>{if(ticket===epoch)await load(ticket,request,true);});},dispose(){epoch++;rows=[];next=undefined;}};
}
