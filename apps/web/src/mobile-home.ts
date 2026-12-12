import {newReeflatId} from '@reeflat/contracts';

export type HomeCard={id:string;view:string;size:'S'|'W';options?:Record<string,string>};
export type HomeLayout={schema:1;icons:string[];cards:HomeCard[];tabs:string[]};
export type HomeCandidate={head:string;value:HomeLayout};
export type HomeSnapshot={value:HomeLayout;state:string;fileId?:string;conflict?:{heads:string[];fingerprint:string;branches:HomeCandidate[]}};
export const homeId=newReeflatId;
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

export function createHome():HomeLayout{
 return {...mobileHome,icons:[...mobileHome.icons],tabs:[...mobileHome.tabs],cards:mobileHome.cards.map(card=>({...card,id:homeId()}))};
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

export function homeRequest({state,conflict}:HomeSnapshot,value:HomeLayout){
 const resolution=conflict?{heads:conflict.heads,fingerprint:conflict.fingerprint}:undefined;
 return {key:'mobile-home',requestId:homeId(),state,value,resolution};
}

const waiting:(()=>void)[]=[];
let opening=0;
export async function reserveCardOpen(){
 if(opening<2)opening++;
 else await new Promise<void>(resolve=>waiting.push(resolve));
 let reserved=true;
 return ()=>{
  if(!reserved)return;
  reserved=false;
  const next=waiting.shift();
  if(next)next();else opening--;
 };
}
