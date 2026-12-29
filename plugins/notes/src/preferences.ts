import declaration from "../manifest/settings.json";
import type {NotesClient,NotesSettingsSnapshot} from "./client";

export type NotesSettings={
 auto_reveal:boolean;show_tag_counts:boolean;font_size:number;line_spacing:number;
 reading_width:number;show_char_count:boolean;new_in_folder:boolean;
};
type Label={zh:string;en:string};
type Field={key:keyof NotesSettings;label:Label;initial:number|boolean;options?:{value:number;label:Label}[]};
export const noteFields=declaration.configuration as Field[];
export const noteDefaults=Object.fromEntries(noteFields.map(field=>[field.key,field.initial])) as NotesSettings;

export function validNotePreferences(value:unknown):value is NotesSettings{
 if(!value||typeof value!=="object"||Object.keys(value).length!==noteFields.length)return false;
 return noteFields.every(field=>{
  const selected=(value as NotesSettings)[field.key];
  return field.options?field.options.some(option=>option.value===selected):typeof selected==="boolean";
 });
}
export function noteTypography(values:NotesSettings){
 return {fontSize:values.font_size||undefined,lineHeight:values.line_spacing/10,readingWidth:values.reading_width};
}
export function preferenceChanges(api:Pick<NotesClient,"readSettings"|"writeSettings">,allocate:()=>Promise<string>,preview:(values:NotesSettings)=>void){
 let base:NotesSettingsSnapshot|undefined,pending:NotesSettingsSnapshot|undefined,draft=noteDefaults;
 let reading=0,saving:Promise<void>|undefined,blocked=false;
 function accept(snapshot:NotesSettingsSnapshot){
  if(base&&snapshot.revision<base.revision)return;
  base=snapshot;pending=undefined;blocked=false;draft=snapshot.values;preview(draft);
 }
 async function refresh(){
  if(saving||blocked)return;
  const generation=++reading,snapshot=await api.readSettings();
  if(generation===reading)accept(snapshot);
 }
 function flush(){
  if(saving)return saving;
  reading++;
  saving=(async()=>{
   while(base&&draft!==base.values){
    const requestId=await allocate();
    pending={...base,values:draft,requestId};
    const result=await api.writeSettings(requestId,base.revision,pending.values);
    if(draft===pending.values)draft=result.values;
    base=result;pending=undefined;
   }
  })().catch(error=>{blocked=true;throw error;}).finally(()=>{saving=undefined;});
  return saving;
 }
 async function reconcile(){
  const result=await api.readSettings();
  if(!pending||pending.requestId!==result.requestId||result.revision!==pending.revision+1||
   !noteFields.every(field=>pending!.values[field.key]===result.values[field.key]))return result;
  if(draft===pending.values)accept(result);
  else{base=result;pending=undefined;blocked=false;await flush();}
 }
 async function change(key:keyof NotesSettings,value:number|boolean){
  if(!base||blocked||draft[key]===value)return;
  const next={...draft,[key]:value};
  if(!validNotePreferences(next))throw Error("invalid_argument");
  draft=next;preview(next);await flush();
 }
 return {refresh,change,reconcile,accept,ready:()=>!!base,busy:()=>!!saving,blocked:()=>blocked};
}
