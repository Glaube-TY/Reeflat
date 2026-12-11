import {StateEffect,StateField,Text,Transaction,EditorState,type ChangeSet,type TransactionSpec,type Compartment,type Extension} from '@codemirror/state';
import {invertedEffects,isolateHistory} from '@codemirror/commands';

export const displaySource=(source:string)=>source.replace(/\r\n?/g,'\n');
export const sourceDocument=(source:string)=>Text.of(displaySource(source).split('\n'));
const replaceRaw=StateEffect.define<string>();
// External replacement invalidates old byte-layout effects together with the mapped text undo.
const restoreEndings=StateEffect.define<string>({map:(value,changes)=>changes.empty?value:undefined});
const endings=(source:string)=>(source.match(/\r\n|\r|\n/g)??[]).map(value=>value==='\r\n'?'C':value==='\r'?'R':'L').join('');
function withEndings(text:Text,map:string){
  if(map.length!==text.lines-1)throw new Error('Markdown line-ending history mismatch');
  let index=0;
  return text.toString().replace(/\n/g,()=>{const value=map[index++];if(value==='C')return '\r\n';if(value==='R')return '\r';if(value==='L')return '\n';throw new Error('Invalid Markdown line-ending history');});
}
function applyChanges(source:string,changes:ChangeSet){
  let raw=0,shown=0,previous=0,newline=/\r\n|\r|\n/.exec(source)?.[0]??'\n';
  const parts:string[]=[];
  const advance=(target:number)=>{
    while(shown<target){
      if(source[raw]==='\r'){
        newline=source[raw+1]==='\n'?'\r\n':'\r';raw+=newline.length;
      }else{if(source[raw]==='\n')newline='\n';raw++;}
      shown++;
    }
  };
  changes.iterChanges((from,to,_fromB,_toB,inserted)=>{
    advance(from);const start=raw,ending=newline;advance(to);newline=ending;
    parts.push(source.slice(previous,start),inserted.toString().replace(/\n/g,ending));previous=raw;
  });
  parts.push(source.slice(previous));return parts.join('');
}
// LF text already lives in CodeMirror's incremental document. Preserve a separate
// byte view only when normalizing line endings would change the saved source.
const sourceField=StateField.define<string|undefined>({
  create:()=>undefined,
  update(source,transaction){
    let replacement:string|undefined,map:string|undefined;
    for(const effect of transaction.effects){if(effect.is(replaceRaw))replacement=effect.value;else if(effect.is(restoreEndings))map=effect.value;}
    if(!transaction.docChanged&&replacement===undefined&&map===undefined)return source;
    if(replacement===undefined&&map===undefined&&source===undefined)return undefined;
    const next=replacement??(map!==undefined?withEndings(transaction.newDoc,map):applyChanges(source!,transaction.changes));
    if(displaySource(next)!==transaction.newDoc.toString())throw new Error('Markdown source projection mismatch');
    return next.includes('\r')?next:undefined;
  },
});
export function sourceExtensions(source:string){
  return [sourceField.init(()=>source.includes('\r')?source:undefined),invertedEffects.of(transaction=>{
    const original=transaction.startState.field(sourceField);
    if(!transaction.docChanged || (original===undefined&&!transaction.effects.some(effect=>effect.is(restoreEndings))))return [];
    return [restoreEndings.of(endings(original??transaction.startState.doc.toString()))];
  })];
}
export const sourceText=(state:EditorState)=>state.field(sourceField)??state.doc.toString();
export function replaceSource(state:EditorState,source:string,setup:Compartment,configuration:Extension,preserveUndo=false):TransactionSpec[]{
  const before=state.doc.toString(),after=displaySource(source);
  let from=0,to=before.length,end=after.length;
  while(from<to&&from<end&&before[from]===after[from])from++;
  while(to>from&&end>from&&before[to-1]===after[end-1]){to--;end--;}
  if(preserveUndo)return [{changes:from===to&&from===end?undefined:{from,to,insert:sourceDocument(after.slice(from,end))},
    effects:replaceRaw.of(source),annotations:Transaction.addToHistory.of(false)}];
  // Separate transactions retire old history while retaining multi-selection and unchanged text ranges.
  return [{effects:setup.reconfigure(EditorState.allowMultipleSelections.of(state.facet(EditorState.allowMultipleSelections)))},
    {changes:from===to&&from===end?undefined:{from,to,insert:sourceDocument(after.slice(from,end))},effects:[replaceRaw.of(source),setup.reconfigure(configuration)],
      annotations:[Transaction.addToHistory.of(false),isolateHistory.of('full')]}];
}
