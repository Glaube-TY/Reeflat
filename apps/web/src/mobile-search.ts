export type SearchItem={id:string;title:string;field:'title'|'body';version:string;snippet?:string};
export type SearchPage={items:SearchItem[];nextCursor?:string;preparing?:boolean};
export type SearchSource={pluginKey:string;sourceKey:string;grant:string};
export type SearchRoute={moduleKey:string;viewKey:string;detail:{operationKey:string;entityId:string};focus?:boolean};
export type SearchGroup={items:SearchItem[];visible:number;cursor?:string;loading:boolean;failed:boolean};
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

export function searchBatch(sources:SearchSource[],query:string,locale:'zh'|'en',
 read:(request:SearchRequest)=>Promise<SearchPage>,publish:(source:SearchSource,group:SearchGroup)=>void,timeout=8000){
 const queue:SearchSource[]=[];
 const groups=new Map<SearchSource,SearchGroup>();
 let running=0,closed=false,submitted=false;
 const update=(source:SearchSource,group:SearchGroup)=>{
  if(closed)return;
  groups.set(source,group);
  publish(source,group);
 };
 const load=async(source:SearchSource)=>{
  const prior=groups.get(source)!;
  let timer:ReturnType<typeof setTimeout>|undefined;
  try{
   const page=await Promise.race([
    read({pluginKey:source.pluginKey,sourceKey:source.sourceKey,grant:source.grant,query,locale,limit:5,cursor:prior.cursor}),
    new Promise<never>((_,reject)=>{timer=setTimeout(()=>reject(Error('search_timeout')),timeout);}),
   ]);
   if(closed)return;
   if(page.preparing&&!page.nextCursor)throw Error('missing_cursor');
   const items=new Map(prior.items.map(item=>[item.id,item]));
   for(const item of page.items){
    if(!items.has(item.id)||item.field==='title')items.set(item.id,item);
   }
   const loading=!!page.preparing&&items.size<prior.visible;
   const priority=(item:SearchItem)=>item.field==='body'?2:item.title.toLowerCase()===query.toLowerCase()?0:1;
   update(source,{visible:prior.visible,items:[...items.values()].sort((a,b)=>priority(a)-priority(b)),cursor:page.nextCursor,loading,failed:false});
   if(loading)queue.push(source);
  }catch{
   update(source,{items:[],visible:5,loading:false,failed:true});
  }finally{
   clearTimeout(timer);running--;pump();
  }
 };
 function pump(){
  while(!closed&&running<2&&queue.length){
   running++;
   void load(queue.shift()!);
  }
 }
 function more(source:SearchSource){
  const prior=groups.get(source);
  if(closed||prior?.loading)return;
  const visible=prior&&!prior.failed?prior.visible+5:5;
  if(prior&&!prior.failed&&!prior.cursor){
   update(source,{...prior,visible});return;
  }
  update(source,{items:prior?.items??[],visible,cursor:prior?.cursor,loading:true,failed:false});
  queue.push(source);pump();
 }
 function start(){
  if(closed||submitted)return;
  submitted=true;
  for(const source of sources)more(source);
 }
 const debounce=setTimeout(start,200);
 return {start,more,close(){closed=true;clearTimeout(debounce);queue.length=0;}};
}
