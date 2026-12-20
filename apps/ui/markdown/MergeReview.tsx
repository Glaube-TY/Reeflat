import {signal, Text, View} from "nsh";
import type {JSX} from "nsh/jsx-runtime";
import {translate,type Language} from "../language";
import {Button} from "../ShellControls";
import {appearanceTokens as theme} from "../native-appearance";
import {Editor} from "./Editor";
import {planTextMerge,resolveTextMerge,type MergeChoice} from "./merge";

export function TextMergeReview(props:{base:string;local:string;remote:string;locale:Language;sides?:{local:string;remote:string};children?:JSX.Element;canApply?:boolean;onApply:(body:string)=>Promise<void>;onDraftChange?:(body:string)=>void}){
 const phrase=(key:string)=>translate(props.locale,"markdown."+key);
 const parts=()=>planTextMerge(props.base,props.local,props.remote),conflicts=()=>parts().filter(part=>"local" in part);
 const choices=signal<(MergeChoice|undefined)[]>([]),index=signal(0),before=signal(false);
 const draft=signal<string|null>(conflicts().length?null:resolveTextMerge(parts()));
 const working=signal(false),composing=signal(false),error=signal("");
 const resolved=()=>resolveTextMerge(parts(),choices());
 const button=(label:string,action:()=>void,disabled=false,selected?:boolean)=><Button label={label} press={action} height={32} selected={selected} disabled={disabled}/>;
 async function apply(){
   const body=draft();if(body===null||working()||composing()||props.canApply===false)return;
   working.set(true);error.set("");
   try{await props.onApply(body);}catch(failure){error.set(failure instanceof Error?failure.message:String(failure));}finally{working.set(false);}
 }
 return <View role="group" style={{gap:12}} accessibilityLabel={phrase("mergeChanges")}>
   <Text style={{fontSize:16,fontWeight:600,color:theme().text}}>{phrase("mergeChanges")}</Text>
   {draft()===null?<><Text style={{fontSize:14,color:theme().text}}>{phrase("chooseTheOverlappingChangesToKeepOtherChanges")}</Text>
    <View class="flex-row flex-wrap items-center" style={{gap:8}}><Text style={{fontSize:14,color:theme().text}}>{phrase("overlap")} {index()+1} / {conflicts().length}</Text>
     {button(phrase("previous"),()=>index.set(index()-1),index()===0)}
     {button(phrase("next"),()=>index.set(index()+1),index()+1===conflicts().length)}
    </View>
    <View class="flex-row flex-wrap items-center" style={{gap:8}}>{(["local","remote"] as const).map(side=><View class="flex-1" style={{gap:6}}>
     <Text style={{fontSize:14,fontWeight:600,color:theme().text}}>{props.sides?.[side]??phrase(side==="local"?"thisDevice":"otherDevices")}</Text>
     <Text style={{padding:10,fontSize:14,backgroundColor:theme()["surface-soft"],borderRadius:6,color:theme().text}}>{conflicts()[index()]?.[side]||phrase("deletedHere")}</Text>
    </View>)}</View>
    <View class="flex-row"><Button variant="text" color={theme()["text-secondary"]} label={(before()?"▾ ":"▸ ")+phrase("beforeEditing")} press={()=>before.set(!before())}/></View>{before()&&<Text style={{fontSize:14,color:theme().text}}>{conflicts()[index()]?.base||phrase("emptyHere")}</Text>}
    <View class="flex-row flex-wrap items-center" style={{gap:8}}>{(["local","remote","both"] as const).map((choice,number)=>button(choice!=="both"&&props.sides?props.sides[choice]:phrase(["keepThisDevice","keepOtherDevices","keepBoth"][number]),()=>{const next=choices().slice();next[index()]=choice;choices.set(next);},false,choices()[index()]===choice))}</View>
    {props.children}{button(phrase("reviewMergedResult"),()=>draft.set(resolved()),resolved()===null||props.canApply===false)}
   </>:<><Text style={{fontSize:14,color:theme().text}}>{phrase("reviewAndEditTheFinalTextThenSave")}</Text>{props.children}
    <Editor profile="input" options={{mode:"source",toolbar:false}} locale={props.locale} source={draft()??""} onChange={body=>{draft.set(body);props.onDraftChange?.(body);}} onCompositionChange={value=>composing.set(value)} label={phrase("mergedContent")} readOnly={working()}/>
    {button(phrase(working()?"checking":"mergeAndSave"),()=>void apply(),working()||composing()||props.canApply===false)}</>}
   {!!error()&&<Text role="alert">{error()}</Text>}
 </View>;
}
