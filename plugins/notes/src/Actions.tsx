import {translate} from '../i18n/messages.mts';
import {useEffect,useRef,useState} from 'react';
import {newReeflatId,type FileWriteOutcome} from '@reeflat/contracts';
import {isKnownRejection,type NoteRow,type NotesClient,type OpenNote,type NoteMutation} from './client.ts';

export function NoteAction({kind,value,api,locale,readOnly,onDone,onCancel}:{kind:'move'|'delete';value:OpenNote;api:NotesClient;locale:'zh'|'en';readOnly:boolean;onDone:(result:(Extract<FileWriteOutcome,{status:'committed'}>&{publishedRevision?:number}))=>Promise<void>;onCancel:()=>void}){
 const zh=locale==='zh';const [rows,setRows]=useState<NoteRow[]>([]),[parent,setParent]=useState(value.note.fields.parentId as string|null??''),[loading,setLoading]=useState(kind==='move'),[busy,setBusy]=useState(false),[error,setError]=useState(''),[uncertain,setUncertain]=useState(false),[refused,setRefused]=useState(false);
 const request=useRef<NoteMutation|undefined>(undefined),working=useRef(false),heading=useRef<HTMLHeadingElement>(null);
 useEffect(()=>{heading.current?.focus();if(kind!=='move')return;const controller=new AbortController();
  void(async()=>{try{const all:NoteRow[]=[];let cursor:string|undefined;
   for(let step=0;step<=103;step++){const page=await api.collection({kind:'all'},cursor,undefined,controller.signal);for(const row of page.items){if(all.some(item=>item.fileId===row.fileId))throw Error('Duplicate parent');all.push(row);}if(!page.nextCursor){if(!controller.signal.aborted)setRows(all);return;}cursor=page.nextCursor;}
   throw Error('Directory limit');
  }catch{if(!controller.signal.aborted){setError(translate(zh, "notes.cannotReadParentNotesCancelAndReopen"));setRefused(true);}}finally{if(!controller.signal.aborted)setLoading(false);}})();return()=>controller.abort();
 },[api,kind,zh]);
 const invalidParent=(row:NoteRow)=>{let at:NoteRow|undefined=row;const seen=new Set<string>();while(at){if(at.fileId===value.file.fileId||seen.has(at.fileId))return true;seen.add(at.fileId);const next:string|null=at.parentId;at=rows.find(item=>item.fileId===next);}return false;};
 const message=()=>setError(translate(zh, "notes.theOperationIsUnconfirmedTheNoteAndOriginal"));
 async function submit(){if(readOnly||working.current||request.current||refused||loading)return;working.current=true;setBusy(true);setError('');
  const input={fileId:value.file.fileId,expectedRevision:value.file.revision,requestId:newReeflatId(),...(kind==='move'?{parentId:parent||null}:{})};request.current=input;let committed=false;
  try{const result=await api.mutate(kind,input);if(result.status!=='committed')throw Error(result.status);committed=true;await onDone(result);}
  catch(cause){if(!committed&&isKnownRejection(cause)){request.current=undefined;setRefused(true);setError(translate(zh, "notes.changeRefusedWithoutRetryCancelAndReadThe"));}else{setUncertain(true);message();}}
  finally{working.current=false;setBusy(false);}
 }
 async function check(){const original=request.current;if(!original||readOnly||working.current)return;working.current=true;setBusy(true);
  try{const result=await api.outcome(original.requestId);if(result.status==='superseded'){request.current=undefined;setUncertain(false);onCancel();return;}if(result.status!=='committed'||result.fileId!==original.fileId||result.revision!==original.expectedRevision+1||result.deleted!==(kind==='delete'))throw Error('unknown');const published=await api.acknowledge(result);await onDone({...result,publishedRevision:published.publishedRevision});}
  catch{message();}finally{working.current=false;setBusy(false);}
 }
 const checkRef=useRef(check);checkRef.current=check;
 useEffect(()=>{if(!uncertain||readOnly)return;void checkRef.current();const timer=setInterval(()=>void checkRef.current(),5000);return()=>clearInterval(timer);},[uncertain,readOnly]);
 return <section className="notes-action" role="region" aria-label={translate(zh, kind==='move' ? "notes.moveNote" : "notes.deleteNote")}><h3 ref={heading} tabIndex={-1}>{translate(zh, kind==='move' ? "notes.moveNote" : "notes.moveToTrashPrompt")}</h3><p>{String(value.note.fields.title)}</p>
  {kind==='move'&&<label>{translate(zh, "notes.parentNote")}<select aria-label={translate(zh, "notes.parentNote")} value={parent} disabled={readOnly||busy||uncertain||loading||refused} onChange={event=>setParent(event.target.value)}><option value="">{translate(zh, "notes.documentsRoot")}</option>{rows.filter(row=>!invalidParent(row)).map(row=><option key={row.fileId} value={row.fileId}>{row.title|| (translate(zh, "notes.untitled"))}</option>)}</select></label>}
  {loading&&<p role="status">{translate(zh, "notes.loading")}</p>}{error&&<p role="alert">{error}</p>}
  {uncertain?<p role="status">{translate(zh, "notes.waitingToSync")}</p>:<><button type="button" disabled={readOnly||busy||loading||refused||kind==='move'&&(parent||null)===(value.note.fields.parentId??null)} onClick={()=>void submit()}>{translate(zh, kind==='move' ? "notes.move" : "notes.moveToTrash")}</button><button type="button" disabled={busy} onClick={onCancel}>{translate(zh, "notes.cancel")}</button></>}
 </section>;
}
