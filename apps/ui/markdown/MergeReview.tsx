import {batch,signal,Text,untracked,View} from "nsh";
import type {JSX} from "nsh/jsx-runtime";
import {translate,type Language} from "../language";
import {Button} from "../ShellControls";
import {appearanceTokens as theme} from "../native-appearance";
import {Editor} from "./Editor";
import {planTextMerge,resolveTextMerge,type MergeChoice,type MergeVersions} from "./merge";

export function reviewEnd(body:string,start:number){
 const end=Math.min(start+2048,body.length);
 return end<body.length&&(/[\ud800-\udbff]/.test(body[end-1])||body[end-1]==="\r"&&body[end]==="\n")?end-1:end;
}

function Passage(props:{source:string;locale:Language;empty?:string;locked?:boolean;onChange?:(body:string)=>void;onCompositionChange?:(value:boolean)=>void}){
 const page=signal({start:0,end:untracked(()=>reviewEnd(props.source,0))}),composing=signal(false),number=signal(0);
 const starts=[0],phrase=(key:string)=>translate(props.locale,"markdown."+key);
 const current=()=>props.source.slice(page().start,page().end);
 function turn(direction:number){
  if(composing())return;
  const next=number()+direction;
  if(direction>0)starts[next]=page().end;
  const start=starts[next];
  batch(()=>{
   page.set({start,end:direction>0?reviewEnd(props.source,start):page().start});
   number.set(next);
  });
 }
 function change(value:string){
  const {start,end}=page();
  batch(()=>{
   props.onChange?.(props.source.slice(0,start)+value+props.source.slice(end));
   page.set({start,end:start+value.length});
  });
 }
 return <View style={{gap:6}}>
  {props.onChange?<View style={{height:220}}><Editor profile="input" resetToken={number()} options={{mode:"source",toolbar:false}} locale={props.locale} source={current()} onChange={change}
   onCompositionChange={value=>{composing.set(value);props.onCompositionChange?.(value);}} label={phrase("mergedContent")} readOnly={props.locked}/></View>:
   <Text style={{padding:10,fontSize:14,backgroundColor:theme()["surface-soft"],borderRadius:6,color:theme().text}}>{current()||props.empty}</Text>}
  {(number()>0||page().end<props.source.length)&&<View class="flex-row flex-wrap items-center" style={{gap:6}}>
   <Button label={phrase("previous")} disabled={number()===0||composing()||props.locked} press={()=>turn(-1)}/>
   <Text style={{color:theme()["text-secondary"]}}>{page().start+1}–{page().end} / {props.source.length}</Text>
   <Button label={phrase("next")} disabled={page().end>=props.source.length||composing()||props.locked} press={()=>turn(1)}/>
  </View>}
 </View>;
}

export function MergeDraft(props:{body:string;locale:Language;locked:boolean;onChange:(body:string)=>void;onCompositionChange:(value:boolean)=>void}){
 return <Passage source={props.body} locale={props.locale} locked={props.locked} onChange={props.onChange} onCompositionChange={props.onCompositionChange}/>;
}

export function MergeChoices(props:{conflicts:readonly MergeVersions[];locale:Language;locked:boolean;sides?:{local:string;remote:string};selected:readonly (MergeChoice|undefined)[];choose:(index:number,choice:MergeChoice)=>void}){
 const index=signal(0),before=signal(false),phrase=(key:string)=>translate(props.locale,"markdown."+key);
 const current=()=>props.conflicts[index()];
 const sideLabel=(side:"local"|"remote")=>props.sides?.[side]??phrase(side==="local"?"thisDevice":"otherDevices");
 const choices=["local","remote","both"] as const;
 const passage=(part:MergeVersions,side:keyof MergeVersions)=><Passage source={part[side]} locale={props.locale} empty={phrase(side==="base"?"emptyHere":"deletedHere")}/>;
 return <View style={{gap:8}}>
  <Text style={{fontSize:14,color:theme().text}}>{phrase("chooseTheOverlappingChangesToKeepOtherChanges")}</Text>
  <View class="flex-row flex-wrap items-center" style={{gap:8}}>
   <Text style={{fontSize:14,color:theme().text}}>{phrase("overlap")} {index()+1} / {props.conflicts.length}</Text>
   <Button label={phrase("previous")} disabled={index()===0} press={()=>index.set(index()-1)}/>
   <Button label={phrase("next")} disabled={index()+1===props.conflicts.length} press={()=>index.set(index()+1)}/>
  </View>
  <View class="flex-row flex-wrap items-center" style={{gap:8}}>{(["local","remote"] as const).map(side=><View class="flex-1" style={{gap:6}}>
   <Text style={{fontSize:14,fontWeight:600,color:theme().text}}>{sideLabel(side)}</Text>
   {passage(current(),side)}
  </View>)}</View>
  <View class="flex-row"><Button variant="text" color={theme()["text-secondary"]} label={(before()?"▾ ":"▸ ")+phrase("beforeEditing")} press={()=>before.set(!before())}/></View>
  {before()&&passage(current(),"base")}
  <View class="flex-row flex-wrap items-center" style={{gap:8}}>{choices.map((choice,n)=>
   <Button label={choice!=="both"&&props.sides?sideLabel(choice):phrase(["keepThisDevice","keepOtherDevices","keepBoth"][n])}
    press={()=>props.choose(index(),choice)} disabled={props.locked} selected={props.selected[index()]===choice}/>)}</View>
 </View>;
}

export function TextMergeReview(props:{base:string;local:string;remote:string;locale:Language;sides?:{local:string;remote:string};children?:JSX.Element;canApply?:boolean;more?:boolean;onApply:(body:string)=>Promise<void>;onDraftChange?:(body:string)=>void}){
 const phrase=(key:string)=>translate(props.locale,"markdown."+key);
 const parts=planTextMerge(props.base,props.local,props.remote),conflicts=parts.filter(part=>"local" in part);
 const choices=signal<(MergeChoice|undefined)[]>([]);
 const draft=signal<string|null>(conflicts.length?null:resolveTextMerge(parts));
 const working=signal(false),composing=signal(false),error=signal("");
 function choose(index:number,choice:MergeChoice){
  const next=choices().slice();next[index]=choice;choices.set(next);
 }
 async function apply(){
   const body=draft();if(body===null||working()||composing()||props.canApply===false)return;
   working.set(true);error.set("");
   try{await props.onApply(body);}catch{error.set(translate(props.locale,"workbench.actionUnconfirmed"));}finally{working.set(false);}
 }
 return <View role="group" style={{gap:12}} accessibilityLabel={phrase("mergeChanges")}>
   <Text style={{fontSize:16,fontWeight:600,color:theme().text}}>{phrase("mergeChanges")}</Text>
   {draft()===null?<><MergeChoices conflicts={conflicts} locale={props.locale} sides={props.sides} locked={working()} selected={choices()} choose={choose}/>
    {props.children}<Button label={phrase("reviewMergedResult")} press={()=>draft.set(resolveTextMerge(parts,choices()))} disabled={conflicts.some((_,i)=>!choices()[i])||props.canApply===false}/>
   </>:<><Text style={{fontSize:14,color:theme().text}}>{phrase("reviewAndEditTheFinalTextThenSave")}</Text>{props.children}
    <MergeDraft body={draft()??""} locale={props.locale} locked={working()} onChange={body=>{draft.set(body);props.onDraftChange?.(body);}} onCompositionChange={value=>composing.set(value)}/>
    <Button label={phrase(working()?"checking":props.more?"next":"mergeAndSave")} press={()=>void apply()} disabled={working()||composing()||props.canApply===false}/></>}
   {!!error()&&<Text role="alert">{error()}</Text>}
 </View>;
}
