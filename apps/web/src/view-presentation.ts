import {createContext,useContext,useLayoutEffect,useState} from 'react';
import viewTokens from '../../../sdk/theme/view-tokens.json' with {type:'json'};
import type {ViewPresentationSettings} from './native';

const encoder=new TextEncoder();
const literalColor='(#[\\da-f]{3,8}|rgba?\\([\\d.%\\s/,]+\\)|transparent)';
const modeColors=new RegExp(`light-dark\\(\\s*${literalColor}\\s*,\\s*${literalColor}\\s*\\)`,'gi');
const essentialTokens=['--rf-color-scheme','--rf-canvas','--rf-surface','--rf-text','--rf-border','--rf-accent','--rf-type-font-family','--rf-type-font-size'];
const publishedTokens=new Set(viewTokens);
const snapshotOrder=[...new Set([...essentialTokens.filter(name=>publishedTokens.has(name)),...viewTokens])];

export function readTheme(style:Pick<CSSStyleDeclaration,'getPropertyValue'>){
 const variables:Record<string,string>={};
 let bytes=2,count=0,limited=false;
 const scheme=style.getPropertyValue('--rf-color-scheme').trim();
 const resolved=new Map<string,string>();
 for(const name of snapshotOrder){
  const source=style.getPropertyValue(name).trim();
  let value=resolved.get(source);
  if(value===undefined){
   value=source;
   if((scheme==='light'||scheme==='dark')&&source.includes('light-dark(')){
    const selected=source.replace(modeColors,(_,light,dark)=>scheme==='dark'?dark:light);
    if(CSS.supports('color',selected)||CSS.supports('box-shadow',selected))value=selected;
   }
   resolved.set(source,value);
  }
  if(!value)continue;
  if(name.length>64||encoder.encode(value).byteLength>512||
   name==='--rf-color-scheme'&&value!=='light'&&value!=='dark'){
   limited=true;
   continue;
  }
  const size=encoder.encode(JSON.stringify(name)+':'+JSON.stringify(value)).byteLength+(count===0?0:1);
  if(count>=512||bytes+size>12288){
   limited=true;
   continue;
  }
  variables[name]=value;
  count++;
  bytes+=size;
 }
 return {variables,limited};
}

export function createViewPresentation(context:string,onFailure:(failed:boolean)=>void){
 let settings:ViewPresentationSettings={language:'zh',icons:null};
 let visible=0,active=true,dirty=true,sent='',pending:Promise<void>|undefined;
 const sample=async()=>{
  while(active&&visible&&dirty){
   await new Promise<number>(resolve=>requestAnimationFrame(resolve));
   if(!active||!visible||!dirty)return;
   dirty=false;
   try{
    const {variables,limited}=readTheme(getComputedStyle(document.documentElement));
    const input={context,...settings,variables};
    const snapshot=JSON.stringify(input);
    if(snapshot!==sent){
     const reply=await window.reeflat!.views.presentation(input);
     if(!reply.ok)throw Error('Presentation unavailable');
     sent=snapshot;
    }
    if(active)onFailure(limited);
   }catch{
    if(active)onFailure(true);
   }
  }
 };
 const schedule=()=>{
  if(active&&visible&&dirty)pending??=sample().finally(()=>{pending=undefined;});
  return pending;
 };
 const invalidate=()=>{dirty=true;void schedule();};
 return {
  start(){active=true;return()=>{active=false;};},
  invalidate,
  configure(input:ViewPresentationSettings){settings=input;invalidate();},
  show(){
   visible++;
   const ready=async()=>{do{await schedule();}while(active&&visible&&dirty);};
   return {ready:ready(),hide:()=>{visible--;}};
  },
 };
}

type Presentation=ReturnType<typeof createViewPresentation>;
export const ViewPresentationContext=createContext<Presentation|undefined>(undefined);

export function useViewPresentation(surfaceId:string|undefined,visible:boolean){
 const presentation=useContext(ViewPresentationContext);
 const [prepared,setPrepared]=useState<{presentation:Presentation;surfaceId:string}>();
 useLayoutEffect(()=>{
  if(!visible||!surfaceId||!presentation){setPrepared(undefined);return;}
  let current=true;
  const display=presentation.show();
  void display.ready.then(()=>{if(current)setPrepared({presentation,surfaceId});});
  return()=>{current=false;display.hide();};
 },[presentation,surfaceId,visible]);
 return visible&&!!prepared&&prepared.presentation===presentation&&prepared.surfaceId===surfaceId;
}
