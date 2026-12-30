import {cleanup,host,mount,signal,View} from "nsh";
import {Editor,type MarkdownHandle} from "./Editor";
import {BlockDirectory,BlockRows} from "./structure";
import {RowHeights} from "./scroll";
import type {EditorMode} from "../editor-options";

function Witness(){
 const identity=signal(0);
 const mode=signal<EditorMode>("preview"),source=signal(""),origin=signal(0),locked=signal(true),font=signal(15),leading=signal(1.8),inset=signal(0),image=signal(48);
 let editor:MarkdownHandle,bindings=0,writes=0,readings=0;
 const measured=new Set<number>(),record=RowHeights.prototype.set,diff=BlockRows.prototype.spliceFrom;
 const geometry={splices:0,replacements:0,retained:0,measurements:0};
 RowHeights.prototype.set=function(row,key,height){
   const changed=record.call(this,row,key,height);
   if(changed){measured.add(row.id);geometry.measurements++;}
   return changed;
 };
 BlockRows.prototype.spliceFrom=function(previous){
   const splice=diff.call(this,previous);
   geometry.splices++;
   if(!splice||splice[1]===previous.length)geometry.replacements++;
   if(splice&&(previous instanceof BlockRows||previous instanceof BlockDirectory)){
     for(let i=0;i<previous.length;i++){
       if((i<splice[0]||i>=splice[0]+splice[1])&&measured.has(previous.at(i).id))geometry.retained++;
     }
   }
   return splice;
 };
 cleanup(()=>{RowHeights.prototype.set=record;BlockRows.prototype.spliceFrom=diff;});
 cleanup(host.on("geometry",()=>host.post("ready",geometry)));
 cleanup(host.on("baseline",()=>{geometry.splices=0;geometry.replacements=0;geometry.retained=0;}));
 cleanup(host.on("source",request=>{
   const next=JSON.parse(String(request));
   if(next.identity)identity.set(next.identity);
   if(next.mode)mode.set(next.mode);
   if(typeof next.start==="number")origin.set(next.start);
   source.set(next.text);locked.set(!!next.locked);
 }));
 cleanup(host.on("focus",at=>editor.navigate(Number(at))));
 cleanup(host.on("insert",value=>editor.insert(String(value))));
 cleanup(host.on("layout",value=>{
   font.set(value?18:15);leading.set(value?2:1.8);inset.set(value?54:0);
 }));
 cleanup(host.on("media",value=>image.set(Number(value))));
 cleanup(host.on("state",()=>host.post("ready",{bindings,writes,value:editor.position().slice(1),tail:source().slice(-6)})));
 cleanup(host.on("frames",value=>{
   readings=Number(value);
   function next(){
     if(readings--<=0)return;
     void editor.viewport().then(position=>{if(position)host.post("ready",position);});
     if(readings>0)requestAnimationFrame(next);
   }
   requestAnimationFrame(next);
 }));
 return <View class="flex-1">
  <Editor resetToken={identity()} bind={current=>{editor=current;bindings++;}} embedded options={{mode:mode(),toolbar:false}}
   label="阅读" source={source()} stream={{id:"one",revision:1,start:origin(),complete:!locked()}} readOnly={locked()}
   fontSize={font()} lineHeight={leading()} readingInset={inset()} onChange={value=>{source.set(value);writes++;}}
   image={()=><View style={{width:96,height:image()}}/>}/>
 </View>;
}
mount(Witness);
