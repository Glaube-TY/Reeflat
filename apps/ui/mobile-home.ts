import {allocate,invoke,type Plugin} from "./workbench";
export type HomeCard={id:string;view:string;size:'S'|'W';options?:Record<string,string>};
export type HomeLayout={schema:1;icons:string[];cards:HomeCard[];tabs:string[]};
export type HomeCandidate={head:string;value:HomeLayout};
export type HomeSnapshot={value:HomeLayout;state:string;fileId?:string;conflict?:{heads:string[];fingerprint:string;branches:HomeCandidate[]}};

export const mobileHome:HomeLayout={
 schema:1,
 icons:['notes/main','tasks/main','calendar/main','journal/main','accounting/main','capsules/main','launcher/main','assistant/main','welcome/main'],
 cards:[
  {id:'01a26a67-56b1-7731-9854-24788fb61643',view:'notes/recent',size:'W'},
  {id:'01a26a67-56b7-7c09-9c1f-1751f48d50d1',view:'tasks/today',size:'S'},
  {id:'01a26a67-56b7-742e-a022-af5f43f29541',view:'notes/favorites',size:'S'},
 ],
 tabs:['notes/main','tasks/main','calendar/main'],
};

export async function createHome():Promise<HomeLayout>{
 const cards=await Promise.all(mobileHome.cards.map(async card=>({...card,id:await allocate()})));
 return {...mobileHome,icons:[...mobileHome.icons],tabs:[...mobileHome.tabs],cards};
}
export function visit(trail:string[],target:string){
 const at=trail.indexOf(target);
 return at<0?[...trail,target]:trail.slice(0,at+1);
}
export function leavePage(pending:Map<string,()=>boolean>,writing:Set<string>,next:()=>void,confirm:(action:()=>void)=>void){
 if(writing.size)return;
 if([...pending.values()].some(check=>check()))confirm(next);else next();
}

export const jsonSize=(value:unknown)=>new TextEncoder().encode(JSON.stringify(value)).length;

export function homeSizeError(value:HomeLayout){
 if(jsonSize(value)<=4096)return;
 let bytes=jsonSize({...value,cards:[]});
 for(const [index,card] of value.cards.entries()){
  bytes+=jsonSize(card)+(index?1:0);
  if(bytes>4096)return card.id;
 }
 return 'layout';
}

export function homeRequest({state,conflict}:HomeSnapshot,value:HomeLayout,requestId:string){
 if(value.schema!==1||value.icons.length>9||value.tabs.length>3||homeSizeError(value))throw Error("invalid_argument");
 return {key:"mobile-home",requestId,state,value,resolution:conflict?{heads:conflict.heads,fingerprint:conflict.fingerprint}:undefined};
}
export function entries(rows:Plugin[],cards=false){
 return rows.filter(row=>row.installed&&row.enabled&&row.registered&&!row.issue&&row.available!==false).flatMap(row=>row.views.filter(view=>view.available!==false&&view.role===(cards?"secondary":"primary")&&view.hosts.includes(cards?"mobileBento":"mobilePage")).map(view=>({route:row.key+"/"+view.key,row,view})));
}
export type Entry=ReturnType<typeof entries>[number];
export const readHome=()=>invoke<HomeSnapshot>("platform.settings.shared.read",{key:"mobile-home",defaultValue:mobileHome});
export const saveHome=async(base:HomeSnapshot,value:HomeLayout,requestId?:string)=>invoke<HomeSnapshot>("platform.settings.shared.change",homeRequest(base,value,requestId??await allocate()));
export const homeWidth=(width:number)=>Math.max(0,Math.min(600,width-32));
export function summaryMetrics(scale:number){
 return {heading:Math.max(52,Math.ceil(24*scale)+16),row:Math.max(48,Math.ceil(38*scale)+10)};
}
export function bentoLayout(size:HomeCard["size"],width:number,viewport:number,scale:number){
 const {heading,row}=summaryMetrics(scale);
 const rows=Math.max(1,Math.min(size==="W"?3:2,Math.floor((viewport/2-heading-2)/row)));
 const half=(width-12)/2;
 return {width:size==="S"&&half>=104+56*scale?half:width,height:heading+row*rows+2,rows};
}
export function bentoVisible(start:number|undefined,box:{top:number;height:number}|undefined,offset:number,viewport:number){
 return start!==undefined&&!!box&&box.height>0&&viewport>0&&start+box.top<offset+viewport&&start+box.top+box.height>offset;
}
export function columns(width:number,scale=1){
 const labelWidth=Math.ceil(48*scale+6);
 return width<Math.max(252,labelWidth*4)?3:width<Math.max(316,labelWidth*5)?4:5;
}
export const pullDistance=(dy:number)=>96*(1-Math.exp(-Math.max(0,dy-8)/88));
export const eligiblePull=(dx:number,dy:number,top:number,touches:number,blocked:boolean)=>!blocked&&touches===1&&top<=1&&dy>8&&dy>Math.abs(dx)*1.3;
export const pullPhase=(dy:number)=>pullDistance(dy)>=56?"armed":"pulling";
export const retryDelay=(index:number)=>Math.min(index,3)*42;
export const releaseAfter=5000;
export function layoutUpdate(previous:HomeSnapshot,next:HomeSnapshot,protectedInput:boolean){
 if(previous.state===next.state&&previous.conflict?.fingerprint===next.conflict?.fingerprint)return "unchanged";
 return protectedInput?"deferred":"apply";
}
export const mayRelease=(visible:boolean,protectedInput:boolean,elapsed:number)=>!visible&&!protectedInput&&elapsed>=releaseAfter;
export function openingQueue(limit:2|3=2){
 let count=0;
 const jobs:(()=>Promise<void>)[]=[];
 function pump(){
  while(count<limit&&jobs.length){
   const job=jobs.shift()!;
   count++;
   void job().finally(()=>{count--;pump();});
  }
 }
 return (job:()=>Promise<void>)=>{jobs.push(job);pump();};
}
export async function refreshCards(cards:(()=>Promise<boolean>)[]){
 let skipped=0;
 const queue=cards.slice();
 const worker=async()=>{while(queue.length){if(!await queue.shift()!().catch(()=>false))skipped++;}};
 await Promise.all([worker(),worker()]);
 return skipped;
}
export function cardEntry(card:HomeCard,index:number,layout:HomeLayout,catalog:Entry[]){
 const entry=catalog.find(row=>row.route===card.view);
 const view=entry?.view;
 if(!entry||!view?.targetViewKey||!view.bento?.sizes.includes(card.size))return;
 if(view.maxInstances!=null&&layout.cards.slice(0,index+1).filter(other=>other.view===card.view).length>view.maxInstances)return;
 if(Object.entries(card.options??{}).some(([key,text])=>typeof text!=="string"||!view.bento?.options?.some(option=>option.key===key&&Array.from(text).length<=(option.maxLength??0))))return;
 return entry;
}
