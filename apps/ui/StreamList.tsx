import {List,signal,cleanup,effect,untracked,type ListRef} from "nsh";
import type {JSX} from "nsh/jsx-runtime";

export type WindowPage<T>={items:T[];nextCursor?:string|null;previousCursor?:string|null};
export type WindowSeek={cursor?:string;around?:string};
export type WindowRequest=WindowSeek&{signal:AbortSignal};
type Direction="replace"|"next"|"previous";
type Reader<P>=(request:WindowRequest)=>Promise<P>;

export function streamWindow<T,P extends WindowPage<T>=WindowPage<T>>(identify:(row:T)=>string,capacity=5){
 const rows=signal<T[]>([]),page=signal<P>(),busy=signal(false),error=signal<unknown>(),more=signal(false),back=signal(false);
 const pages:{request:WindowSeek;result:P}[]=[],trail:WindowSeek[]=[];
 const maximum=Math.max(3,capacity);
 let read:Reader<P>|undefined,visible:string|undefined,controller:AbortController|undefined,flight:Promise<void>|undefined;
 let failed:{direction:Direction;request:WindowSeek}|undefined;
 function cancel(){
  controller?.abort();controller=undefined;flight=undefined;busy.set(false);
 }
 function reset(){
  cancel();read=undefined;visible=undefined;failed=undefined;
  pages.length=0;trail.length=0;
  rows.set([]);page.set(undefined);error.set(undefined);more.set(false);back.set(false);
 }
 function publish(direction:Direction,request:WindowSeek,result:P){
  const token=direction==="previous"?result.previousCursor:result.nextCursor;
  const prior=direction==="replace"?[]:pages;
  if(token&&(token===request.cursor||prior.some(entry=>entry.request.cursor===token)||direction==="next"&&trail.some(entry=>entry.cursor===token)))throw Error("cursor_loop");
  const seen=new Set<string>();
  for(const item of result.items){
   const id=identify(item);
   if(!id||seen.has(id))throw Error("invalid_page");
   seen.add(id);
  }
  if(prior.some(entry=>entry.result.items.some(row=>seen.has(identify(row)))))throw Error("overlapping_page");
  if(direction==="replace"){pages.length=0;trail.length=0;}
  if(direction==="previous"){
   if(!pages[0]?.result.previousCursor)trail.pop();
   pages.unshift({request,result});
   if(pages.length>maximum)pages.pop();
  }else{
   pages.push({request,result});
   if(pages.length>maximum){
    const removed=pages.shift()!;
    if(!pages[0]!.result.previousCursor){
     trail.push(removed.request);
     if(trail.length>32)trail.shift();
    }
   }
  }
  const items=pages.flatMap(entry=>entry.result.items);
  if(!items.some(row=>identify(row)===visible))visible=items[0]&&identify(items[0]);
  rows.set(items);page.set(result);
  more.set(!!pages[pages.length-1]?.result.nextCursor);
  back.set(!!pages[0]?.result.previousCursor||trail.length>0);
 }
 function load(direction:Direction,request:WindowSeek):Promise<void>{
  if(flight)return flight;
  const reader=read;
  if(!reader)return Promise.resolve();
  const active=new AbortController();
  controller=active;busy.set(true);error.set(undefined);failed=undefined;
  flight=Promise.resolve().then(async()=>{
   if(active.signal.aborted)return;
   const result=await reader({...request,signal:active.signal});
   if(!active.signal.aborted)publish(direction,request,result);
  }).catch(reason=>{
   if(!active.signal.aborted){failed={direction,request};error.set(reason??Error("read_failed"));}
  }).finally(()=>{
   if(controller===active){flight=undefined;controller=undefined;busy.set(false);}
  });
  return flight;
 }
 function start(reader:Reader<P>,around?:string){
  reset();read=reader;visible=around;
  return load("replace",around?{around}:{});
 }
 function refresh(reader=read){
  cancel();read=reader;
  return load("replace",visible?{around:visible}:{});
 }
 function next(){
  const cursor=pages[pages.length-1]?.result.nextCursor;
  return !failed&&cursor?load("next",{cursor}):flight??Promise.resolve();
 }
 function previous(){
  const cursor=pages[0]?.result.previousCursor;
  const request=cursor?{cursor}:trail[trail.length-1];
  return !failed&&request?load("previous",request):flight??Promise.resolve();
 }
 function retry(){return failed?load(failed.direction,failed.request):flight??Promise.resolve();}
 return {rows,page,busy,error,more,back,start,reset,refresh,cancel,next,previous,retry,mark:(id:string)=>{visible=id;}};
}

export function StreamList<T>(props:{
 rows:readonly T[];identify:(row:T)=>string;render:(row:T,index:number)=>JSX.Element;
 header?:()=>JSX.Element;footer?:()=>JSX.Element;onEnd?:()=>void;onStart?:()=>void;
 onVisible?:(id:string)=>void;bind?:(scroll:(index:number)=>void)=>void;
 onPosition?:(height:number,viewport:number,top:number)=>void;
 followThreshold?:number;
 enabled?:boolean;estimatedItemSize?:number;testID?:string;
}){
 let list:ListRef|undefined,visible:{id:string;offset:number}|undefined;
 let frame=0,restore=0,alive=true,revision=0,position=0,userMoves=0,viewport=0;
 let first="",last="",initial=0;
 const size=()=>props.estimatedItemSize??44;
 const idAt=(index:number)=>props.rows[index]===undefined?"":props.identify(props.rows[index]!);
 function observe(){
  const ticket=++revision;
  cancelAnimationFrame(frame);
  frame=requestAnimationFrame(async()=>{
   if(!alive||props.enabled===false)return;
   const top=await list?.measureScrollPosition();
   if(!alive||ticket!==revision||!top)return;
   const id=idAt(top.index);
   if(id){visible={id,offset:top.offset};props.onVisible?.(id);}
  });
 }
 function forward(){
  if(!alive||props.enabled===false||!props.rows.length)return;
  const edge=idAt(props.rows.length-1);
  if(!edge||edge===last||!userMoves&&initial>=2&&(initial>=4||props.rows.length*size()>=viewport))return;
  last=edge;initial++;props.onEnd?.();
 }
 function backward(){
  const edge=idAt(0);
  if(!alive||props.enabled===false||!edge||edge===first||!userMoves)return;
  first=edge;props.onStart?.();
 }
 props.bind?.(index=>{
  ++revision;cancelAnimationFrame(restore);
  if(index===-1)list?.scrollToEnd({animated:false});
  else if(index>=0&&index<props.rows.length)list?.scrollToIndex({index,animated:false});
  observe();
 });
 effect(()=>{
  const items=props.rows;
  if(!items.length){first=last="";visible=undefined;initial=position=userMoves=0;return;}
  if(props.enabled===false)return;
  const target=props.followThreshold===undefined?visible:undefined,ticket=++revision;
  cancelAnimationFrame(restore);
  restore=requestAnimationFrame(async()=>{
   if(!alive||ticket!==revision||!list)return;
   const index=target?items.findIndex(row=>props.identify(row)===target.id):-1;
   if(index>=0&&target){
    const current=await list.measureScrollPosition();
    if(!alive||ticket!==revision)return;
    if(current&&(current.index!==index||Math.abs(current.offset-target.offset)>1))
     list.scrollToIndex({index,viewOffset:-target.offset,animated:false});
   }
   observe();
  });
 });
 cleanup(()=>{alive=false;cancelAnimationFrame(frame);cancelAnimationFrame(restore);});
 return <List class="flex-1" testID={props.testID} each={props.rows} ref={node=>list=node} keyExtractor={props.identify}
  initialScrollAtEnd={props.followThreshold!==undefined}
  maintainVisibleContentPosition={props.followThreshold===undefined?undefined:{autoscrollToBottomThreshold:props.followThreshold,animated:false}}
  header={props.header} footer={props.footer} estimatedItemSize={size()}
  onLayout={event=>viewport=event.bounds.size.height}
  onScroll={event=>{
   const y=event.offset.y;
   props.onPosition?.(event.contentSize.height,viewport||event.size.height,y);
   if(position!==y){
    if(y>position)first="";else last="";
    position=y;userMoves++;
    observe();
   }
  }}
  onLoadMore={forward} onLoadMoreAtStart={backward}
  onPrefetch={({first:from,last:to})=>untracked(()=>{if(to>=props.rows.length-2)forward();else if(from<=1)backward();})}>
  {(row,index)=><>{props.render(row(),index())}</>}
 </List>;
}
