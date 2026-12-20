import {parseNote,parseNotePrefix} from './markdown';

export default {
 title(source:string,complete:boolean,id:string){
  const header=parseNotePrefix(source,complete);
  if(header?.fields.id===id)return String(header.fields.title);
 },
 validate(source:string,id:string){parseNote(source,id);},
};
