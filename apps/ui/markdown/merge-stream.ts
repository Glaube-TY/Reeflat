import {changedRegion,mergeBoundary,type MergeVersions} from "./merge";

type Section={start:number;end:number;versions:MergeVersions};
type Reader=AsyncIterable<string>;
type Review={length:number;sections:Section[]};

function windowReader(source:Reader){
 const reader=source[Symbol.asyncIterator]();
 let tail="",done=false;
 return {
  async fill(){
   while(!done&&tail.length<65536){
    const frame=await reader.next();
    if(frame.done)done=true;else tail+=frame.value;
   }
   return {text:tail,done};
  },
  consume(units:number){tail=tail.slice(units);}
 };
}

export async function scanVersions(base:Reader,local:Reader,remote:Reader):Promise<Review|null>{
 const readers=[base,local,remote].map(windowReader),sections:Section[]=[];
 let length=0,retained=0;
 for(;;){
  const [origin,left,right]=await Promise.all(readers.map(reader=>reader.fill()));
  const versions={base:origin.text,local:left.text,remote:right.text};
  const last=origin.done&&left.done&&right.done;
  if(!last){
   const end=mergeBoundary(versions);
   if(!end)return null;
   versions.base=origin.text.slice(0,end.base);
   versions.local=left.text.slice(0,end.local);
   versions.remote=right.text.slice(0,end.remote);
   readers[0].consume(end.base);readers[1].consume(end.local);readers[2].consume(end.remote);
  }
  if(!length&&last)return {length:versions.base.length,sections:[{start:0,end:versions.base.length,versions}]};
  if(versions.base!==versions.local||versions.base!==versions.remote){
   const region=changedRegion(versions);
   retained+=region.versions.base.length+region.versions.local.length+region.versions.remote.length;
   if(retained>262144||sections.length>=128)return null;
   sections.push({start:length+region.start,end:length+region.end,versions:region.versions});
  }
  length+=versions.base.length;
  if(last)return {length,sections};
 }
}

export async function* mergeFrames(base:Reader,review:Review,edits:readonly string[]){
 let offset=0,index=0;
 if(edits.length!==review.sections.length)throw Error("incomplete_review");
 for await(const text of base){
  const end=offset+text.length;
  let cursor=offset;
  while(index<review.sections.length){
   const section=review.sections[index];
   if(section.start>end)break;
   if(cursor<section.start)yield text.slice(cursor-offset,section.start-offset);
   const stop=Math.min(section.end,end);
   cursor=Math.max(cursor,section.start);
   if(text.slice(cursor-offset,stop-offset)!==section.versions.base.slice(cursor-section.start,stop-section.start))throw Error("version_changed");
   cursor=stop;
   if(section.end>end)break;
   if(typeof edits[index]!=="string")throw Error("incomplete_review");
   yield edits[index++];
  }
  if(cursor<end)yield text.slice(cursor-offset);
  offset=end;
 }
 if(offset!==review.length||index!==edits.length)throw Error("version_changed");
}
