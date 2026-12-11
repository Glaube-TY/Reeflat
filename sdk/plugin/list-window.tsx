import {useLayoutEffect,useMemo,useRef,useState,type Key,type ReactElement} from 'react';

export interface ListWindowNavigation {
 reveal(index:number,focusSelector?:string):void;
}

function rowAt(offsets:readonly number[],position:number){
 let first=0,last=offsets.length-1;
 while(first<last){
  const middle=Math.floor((first+last)/2);
  if(offsets[middle+1]<=position)first=middle+1;
  else last=middle;
 }
 return first;
}

export function ListWindow<Row>({rows,identify,render,active,className,navigation}:{
 rows:readonly Row[];
 identify:(row:Row)=>Key;
 render:(row:Row,index:number)=>ReactElement;
 active:boolean;
 className?:string;
 navigation?:{current:ListWindowNavigation|null};
}){
 const list=useRef<HTMLUListElement>(null);
 const actualSizes=useRef(new Map<Key,number>());
 const focus=useRef<{index:number;selector:string}|undefined>(undefined);
 const [viewport,setViewport]=useState({top:0,height:0});
 const [measure,scheduleMeasure]=useState(0);
 const keys=useMemo(()=>rows.map(identify),[rows,identify]);
 const offsets=useMemo(()=>{
  const offsets=[0];
  for(const key of keys)offsets.push(offsets[offsets.length-1]+(actualSizes.current.get(key)??44));
  return offsets;
 },[keys,measure]);
 const first=Math.max(0,rowAt(offsets,viewport.top)-6);
 const end=Math.min(rows.length,rowAt(offsets,viewport.top+viewport.height)+7);

 useLayoutEffect(()=>{
  const node=list.current,scroller=node?.parentElement;
  if(!active||!node||!scroller)return;
  const read=()=>{
   if(!scroller.clientHeight)return;
   const top=scroller.getBoundingClientRect().top-node.getBoundingClientRect().top;
   const height=scroller.clientHeight;
   setViewport(old=>old.top===top&&old.height===height?old:{top,height});
  };
  const observer=new ResizeObserver(read);
  observer.observe(scroller);
  observer.observe(node);
  scroller.addEventListener('scroll',read,{passive:true});
  read();
  return()=>{
   observer.disconnect();
   scroller.removeEventListener('scroll',read);
  };
 },[active]);

 useLayoutEffect(()=>{
  if(!active)return;
  const observer=new ResizeObserver(entries=>{
   let changed=false;
   for(const entry of entries){
    const key=keys[Number((entry.target as HTMLElement).dataset.listIndex)];
    const height=entry.borderBoxSize[0]?.blockSize??entry.target.getBoundingClientRect().height;
    if(key!==undefined&&height>0&&actualSizes.current.get(key)!==height){
     actualSizes.current.set(key,height);
     changed=true;
    }
   }
   if(changed)scheduleMeasure(version=>version+1);
  });
  const items=list.current?.querySelectorAll(':scope > [data-list-index]');
  items?.forEach(row=>observer.observe(row));
  const target=focus.current;
  if(target){
   const button=list.current?.querySelector<HTMLElement>('[data-list-index="'+target.index+'"] '+target.selector);
   if(button){focus.current=undefined;button.focus({preventScroll:true});}
  }
  return()=>observer.disconnect();
 },[active,first,end,keys]);

 useLayoutEffect(()=>{
  if(!navigation||!active)return;
  navigation.current={reveal(index,selector){
   const node=list.current,scroller=node?.parentElement;
   if(!node||!scroller||index<0||index>=keys.length)return;
   if(selector)focus.current={index,selector};
   const top=scroller.getBoundingClientRect().top-node.getBoundingClientRect().top;
   const visibleEnd=top+scroller.clientHeight;
   if(offsets[index]<top)scroller.scrollTop+=offsets[index]-top;
   else if(offsets[index+1]>visibleEnd)scroller.scrollTop+=offsets[index+1]-visibleEnd;
   const row=node.querySelector<HTMLElement>('[data-list-index="'+index+'"]');
   if(row&&selector){
    focus.current=undefined;
    row.querySelector<HTMLElement>(selector)?.focus({preventScroll:true});
   }
  }};
  return()=>{navigation.current=null;};
 },[active,keys,offsets,navigation]);

 return <ul ref={list} className={className} style={{paddingBlockStart:offsets[first],paddingBlockEnd:offsets[rows.length]-offsets[end]}}>
  {rows.slice(first,end).map((row,index)=>render(row,index+first))}
 </ul>;
}
