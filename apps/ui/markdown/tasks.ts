import {TextView,type TextViewBlock,type TextViewListItem} from "nsh/base";
import {previewLimit} from "./structure";

const parse=(source:string)=>TextView.parse(source,{html:false,math:false,alerts:false});
function tasks(document:ReturnType<typeof parse>){
 const items:TextViewListItem[]=[];
 function visit(blocks:TextViewBlock[]){
  for(const block of blocks){
   if(block.type==="list")for(const item of block.items){
    if(typeof item.checked==="boolean")items.push(item);
    visit(item.children);
   }
   else if("children" in block&&block.children)visit(block.children);
  }
 }
 visit(document.blocks);
 for(const note of document.footnotes??[])visit(note.children);
 return items;
}
export function taskOffset(source:string,index:number,checked:boolean){
 if(!Number.isSafeInteger(index)||index<0||source.length>previewLimit)return;
 const document=parse(source),items=tasks(document);
 const target=items[index];
 if(!target||target.checked===checked)return;
 target.checked=checked;
 const expected=JSON.stringify(document);
 const candidates=[...source.matchAll(/\[[ xX]\]/g)].map(match=>match.index+1);
 function matches(through:number){
  const changed=source.replace(/\[([ xX])\]/g,(original,marker:string,start:number)=>start+1<=through&&checked===(marker===" ")?checked?"[x]":"[ ]":original);
  return tasks(parse(changed))[index]?.checked===checked;
 }
 let low=0,high=candidates.length-1;
 while(low<high){
  const middle=(low+high)>>1;
  if(matches(candidates[middle]))high=middle;else low=middle+1;
 }
 const offset=candidates[low];
 if(offset===undefined)return;
 const changed=source.slice(0,offset)+(checked?"x":" ")+source.slice(offset+1);
 return JSON.stringify(parse(changed))===expected?offset:undefined;
}
