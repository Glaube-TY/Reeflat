import {openingQueue} from "./mobile-home";
import {resourceImage} from "./shared-controls";
import type {ResourceItem} from "../../sdk/plugin/resource-client";

export const resourceIdentity=(scope:string,row:ResourceItem&{iconEpoch?:number})=>JSON.stringify([scope,row.id,row.kind,row.uri,row.title,row.revision,row.iconEpoch]);

type Picture={identity:string;source:string|Promise<string|null>;retired?:boolean};

export function resourcePictures(){
 const queue=openingQueue();
 const cache=new Map<string,Picture>();
 const key=(identity:string,pixels:number)=>identity+":"+pixels;
 function read(identity:string,pixels:number,load:()=>Promise<unknown>){
  const name=key(identity,pixels),hit=cache.get(name);
  if(hit){
   cache.delete(name);cache.set(name,hit);
   return hit.source;
  }
  const source=new Promise<string|null>(resolve=>queue(async()=>{
   try{
    const value=await Promise.resolve().then(()=>picture.retired?null:load());
    resolve(picture.retired?null:resourceImage(value));
   }
   catch{resolve(null);}
  }));
  const picture:Picture={identity,source};
  if(cache.size>=256)cache.delete(cache.keys().next().value!);
  cache.set(name,picture);
  void source.then(result=>{
   if(cache.get(name)!==picture)return;
   if(result)picture.source=result;
   else cache.delete(name);
  });
  return source;
 }
 return {
  retain(identities:Set<string>){
   for(const [name,picture] of cache)if(!identities.has(picture.identity)){picture.retired=true;cache.delete(name);}
  },
  peek(identity:string,pixels:number){
   const source=cache.get(key(identity,pixels))?.source;
   return typeof source==="string"?source:null;
  },
  bind(show:(source:string|null)=>void){
   let generation=0,previous:string|undefined;
   return (identity:string,pixels:number,load?:()=>Promise<unknown>)=>{
    const ticket=++generation,source=load&&read(identity,pixels,load);
    if(typeof source==="string")show(source);
    else{
     if(previous!==undefined&&previous!==identity)show(null);
     if(source)void source.then(result=>{if(ticket===generation&&result)show(result);});
    }
    previous=identity;
    return ()=>{generation++;};
   };
  }
 };
}
