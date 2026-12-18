export type SearchItem={id:string;title:string;field:'title'|'body';version:string;snippet?:string};
export type SearchPage={items:SearchItem[];nextCursor?:string;preparing?:boolean};
export type SearchSource={pluginKey:string;sourceKey:string;state:string};
export type SearchRoute={moduleKey:string;viewKey:string;detail:{operationKey:string;entityId:string};focus?:boolean};
export type SearchGroup={items:SearchItem[];visible:number;cursor?:string;loading:boolean;failed:boolean;incomplete:boolean;blocked?:boolean};
export type SearchRequest=SearchSource&{query:string;locale:'zh'|'en';cursor?:string;limit:number};

export function waitForSearchDialog(surfaceId:string,requestId:string,refresh:()=>void){
 const dialogs=window.reeflat?.dialogs;
 if(!dialogs)throw Error('navigation_unavailable');
 return new Promise<void>((resolve,reject)=>{
  let shown=false;
  const deadline=setTimeout(()=>{unsubscribe();reject(Error('navigation_unavailable'));},8000);
  const observe=(state:import('./native').NativeDialogState)=>{
   if(state.items.some(item=>item.surfaceId===surfaceId&&item.requestId===requestId)){
    shown=true;
    clearTimeout(deadline);
   }else if(shown){
    unsubscribe();resolve();
   }
  };
  const unsubscribe=dialogs.onState(observe);
  void dialogs.state().then(reply=>{if(reply.ok&&reply.result)observe(reply.result);}).catch(()=>{});
  refresh();
 });
}

export function matchEntries<T extends {route:string;labels:string[]}>(entries:T[],query:string){
 const term=query.trim().toLowerCase();
 return entries.map(entry=>{
  const ranks=entry.labels.map(text=>{
   const label=text.toLowerCase();
   return label===term?0:label.startsWith(term)?1:label.includes(term)?2:3;
  });
  return {entry,rank:Math.min(...ranks)};
 }).filter(match=>match.rank<3).sort((a,b)=>a.rank-b.rank).map(match=>match.entry);
}

const maxAutoPages=3,roundBudgetMs=1500;
type Round={controller:AbortController;deadline:number;timer:ReturnType<typeof setTimeout>;cursors:Set<string>};
type SearchWork=()=>Promise<void>;
const queue=new Map<Round,SearchWork>();
let running=0;

function schedule(round:Round,work:SearchWork){
 queue.set(round,work);
 pump();
}

function pump(){
 while(running<2&&queue.size){
  const [round,work]=queue.entries().next().value!;
  queue.delete(round);
  running++;
  void work().finally(()=>{running--;pump();});
 }
}

export function exhausted(group?:SearchGroup){
 return !!group&&!group.loading&&!group.failed&&!group.incomplete&&!group.items.length&&!group.cursor;
}

export function searchBatch(sources:SearchSource[],query:string,locale:'zh'|'en',
 read:(request:SearchRequest,signal:AbortSignal)=>Promise<SearchPage>,publish:(source:SearchSource,group:SearchGroup)=>void,timeout=8000){
 const groups=new Map<SearchSource,SearchGroup>();
 const rounds=new Map<SearchSource,Round>();
 const term=query.toLowerCase();
 let closed=false,submitted=false,paused=false;
 const rank=(item:SearchItem)=>{
  if(item.field==='body')return 3;
  const title=item.title.toLowerCase();
  return title===term?0:title.startsWith(term)?1:2;
 };
 function update(source:SearchSource,group:SearchGroup){
  groups.set(source,group);
  publish(source,group);
 }
 function stop(source:SearchSource,round:Round){
  rounds.delete(source);
  queue.delete(round);
  clearTimeout(round.timer);
  round.controller.abort();
 }
 function interrupt(source:SearchSource,round:Round,failed=false){
  if(rounds.get(source)!==round)return;
  stop(source,round);
  update(source,{...groups.get(source)!,loading:false,incomplete:!failed,failed});
 }
 async function load(source:SearchSource,round:Round){
  if(performance.now()>=round.deadline)return interrupt(source,round);
  const prior=groups.get(source)!;
  const timer=setTimeout(()=>interrupt(source,round,true),timeout);
  try{
   round.cursors.add(prior.cursor??'');
   const page=await read({pluginKey:source.pluginKey,sourceKey:source.sourceKey,state:source.state,query,locale,limit:5,cursor:prior.cursor},round.controller.signal);
   if(rounds.get(source)!==round)return;
   if(page.preparing&&!page.nextCursor||page.nextCursor&&round.cursors.has(page.nextCursor))throw Error('invalid_cursor');
   const items=new Map(prior.items.map(item=>[item.id,item]));
   for(const item of page.items){
    if(!items.has(item.id)||item.field==='title')items.set(item.id,item);
   }
   const preparing=!!page.preparing&&items.size<prior.visible;
   const loading=preparing&&round.cursors.size<maxAutoPages&&performance.now()<round.deadline;
   if(!loading){
    clearTimeout(round.timer);
    rounds.delete(source);
   }
   update(source,{visible:prior.visible,items:[...items.values()].sort((a,b)=>rank(a)-rank(b)),cursor:page.nextCursor,loading,failed:false,incomplete:preparing&&!loading});
   if(loading&&rounds.get(source)===round)schedule(round,()=>load(source,round));
  }catch(error){
   if(rounds.get(source)!==round)return;
   stop(source,round);
   const code=error instanceof Error?('code' in error?error.code:error.message):'';
   const blocked=code==='forbidden'||code==='unauthorized';
   const keep=blocked||code==='conflict'?{items:[],visible:5}:prior;
   update(source,{...keep,loading:false,failed:true,incomplete:false,blocked});
  }finally{clearTimeout(timer);}
 }
 function more(source:SearchSource){
  const prior=groups.get(source);
  if(closed||paused||prior?.loading||prior?.blocked||!sources.includes(source))return;
  const visible=prior?prior.visible+(prior.failed||prior.incomplete?0:5):5;
  if(prior&&!prior.failed&&!prior.incomplete&&(!prior.cursor||prior.items.length>=visible)){
   update(source,{...prior,visible});return;
  }
  const round:Round={controller:new AbortController(),cursors:new Set(),deadline:performance.now()+roundBudgetMs,
   timer:setTimeout(()=>interrupt(source,round),roundBudgetMs)};
  rounds.set(source,round);
  update(source,{items:prior?.items??[],visible,cursor:prior?.cursor,loading:true,failed:false,incomplete:false});
  if(rounds.get(source)===round)schedule(round,()=>load(source,round));
 }
 function start(){
  if(closed||paused||submitted)return;
  submitted=true;
  for(const source of sources)more(source);
 }
 let debounce=setTimeout(start,200);
 return {start,more,setPaused(value:boolean){
  if(closed||paused===value)return;
  paused=value;
  clearTimeout(debounce);
  if(paused){for(const [source,round] of rounds)interrupt(source,round);}
  else if(!submitted)debounce=setTimeout(start,200);
 },close(){
  closed=true;clearTimeout(debounce);
  for(const [source,round] of rounds)stop(source,round);
  groups.clear();
 }};
}
