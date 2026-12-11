import {EditorSelection,type EditorState,type StateCommand,type ChangeSpec,type SelectionRange} from '@codemirror/state';
import {isolateHistory} from '@codemirror/commands';
import {syntaxTree,ensureSyntaxTree} from '@codemirror/language';

export type InlineFormat='bold'|'italic'|'strike'|'code';
export type ListFormat='none'|'bullet'|'ordered'|'task';
const inlineNodes={bold:'StrongEmphasis',italic:'Emphasis',strike:'Strikethrough',code:'InlineCode'};
const delimiters={bold:'**',italic:'*',strike:'~~',code:'`'};
function ancestor(state:EditorState,position:number,names:RegExp,bias:-1|1=1){
  for(let node=syntaxTree(state).resolveInner(position,position===state.doc.length?-1:bias);node;node=node.parent!){
    if(names.test(node.name))return node;
  }
  return null;
}
function inlineNode(state:EditorState,range:SelectionRange,kind:InlineFormat){
  const node=ancestor(state,range.from,new RegExp('^'+inlineNodes[kind]+'$'));
  return node&&node.from<=range.from&&node.to>=range.to&&(!range.empty||node.from<range.from&&node.to>range.to)?node:null;
}
function selectedLines(state:EditorState){
  const numbers=new Set<number>();
  for(const range of state.selection.ranges){
    const last=state.doc.lineAt(range.empty?range.to:Math.max(range.from,range.to-1)).number;
    for(let number=state.doc.lineAt(range.from).number;number<=last;number++)numbers.add(number);
  }
  return [...numbers].sort((a,b)=>a-b).map(number=>state.doc.line(number));
}
function parts(text:string){
  const leading=/^[ \t]*(?:>[ \t]*)*/.exec(text)![0],rest=text.slice(leading.length);
  const list=/^(?:[-+*]|\d+[.)])(?:[ \t]+|$)(?:\[[ xX]\](?:[ \t]+|$))?/.exec(rest)?.[0]??'';
  const heading=/^#{1,6}(?:[ \t]+|$)/.exec(rest.slice(list.length))?.[0]??'';
  const kind:ListFormat=!list?'none':/\[[ xX]\]/.test(list)?'task':/^\d/.test(list)?'ordered':'bullet';
  return {leading,list,heading,kind,content:rest.slice(list.length+heading.length)};
}
function literal(state:EditorState,position:number){return ancestor(state,position,/^(FencedCode|CodeBlock)$/,-1)??ancestor(state,position,/^(FencedCode|CodeBlock)$/);}
function ready(state:EditorState){return !state.readOnly&&!!ensureSyntaxTree(state,selectedLines(state).at(-1)!.to,100);}
function changed(state:EditorState,dispatch:Parameters<StateCommand>[0]['dispatch'],edits:ChangeSpec[]){
  if(!edits.length)return false;
  const changes=state.changes(edits),selection=EditorSelection.create(state.selection.ranges.map(range=>
    EditorSelection.range(changes.mapPos(range.anchor,1),changes.mapPos(range.head,1))),state.selection.mainIndex);
  dispatch(state.update({changes,selection,userEvent:'input.format',annotations:isolateHistory.of('full'),scrollIntoView:true}));return true;
}
export function formatting(state:EditorState){
  const contexts=selectedLines(state).map(line=>{
    const p=parts(line.text),heading=ancestor(state,line.to,/^(ATXHeading[1-6]|SetextHeading[12])$/,-1);
    return {...p,level:heading?Number(heading.name.at(-1)):0,code:!!literal(state,line.to)};
  });
  const same=<T,>(values:T[])=>values.every(value=>value===values[0])?values[0]:null;
  return {heading:same(contexts.map(value=>value.level)),list:same(contexts.map(value=>value.kind)),
    quote:contexts.every(value=>value.leading.includes('>')),codeBlock:contexts.some(value=>value.code),
    bold:state.selection.ranges.every(range=>!!inlineNode(state,range,'bold')),
    italic:state.selection.ranges.every(range=>!!inlineNode(state,range,'italic')),
    strike:state.selection.ranges.every(range=>!!inlineNode(state,range,'strike')),
    code:state.selection.ranges.every(range=>!!inlineNode(state,range,'code'))};
}
export const setHeading=(level:number):StateCommand=>({state,dispatch})=>{
  if(!Number.isInteger(level)||level<0||level>6||!ready(state))return false;
  const lines=selectedLines(state);if(lines.some(line=>literal(state,line.to)))return false;
  const edits:ChangeSpec[]=[],handled=new Set<number>();
  for(const line of lines){
    const setext=ancestor(state,line.to,/^SetextHeading[12]$/,-1);
    if(setext){
      if(handled.has(setext.from))continue;handled.add(setext.from);
      const text=state.sliceDoc(setext.from,setext.to).split('\n').slice(0,-1).map((value,index)=>index?value.slice(parts(value).leading.length):value).join(' ');
      edits.push({from:setext.from,to:setext.to,insert:(level?'#'.repeat(level)+' ':'')+text});continue;
    }
    const p=parts(line.text),from=line.from+p.leading.length+p.list.length,insert=level?'#'.repeat(level)+' ':'';
    if(p.heading===insert)continue;
    edits.push({from,to:from+p.heading.length,insert});
    if(!level&&p.heading){const closing=/[ \t]+#+[ \t]*$/.exec(line.text);if(closing)edits.push({from:Math.max(from+p.heading.length,line.from+closing.index),to:line.to});}
  }
  return changed(state,dispatch,edits);
};
export const setList=(kind:Exclude<ListFormat,'none'>):StateCommand=>({state,dispatch})=>{
  if(!ready(state))return false;const lines=selectedLines(state);if(lines.some(line=>literal(state,line.to)))return false;
  const active=lines.filter(line=>line.text.trim()||lines.length===1).every(line=>parts(line.text).kind===kind),edits:ChangeSpec[]=[],numbers=new Map<string,number>();
  for(const line of lines){
    if(lines.length>1&&!line.text.trim())continue;const p=parts(line.text);
    const number=(numbers.get(p.leading)??0)+1;numbers.set(p.leading,number);
    const marker=active?'':kind==='bullet'?'- ':kind==='ordered'?number+'. ':p.kind==='task'?p.list:'- [ ] ';
    edits.push({from:line.from+p.leading.length,to:line.from+p.leading.length+p.list.length+p.heading.length,insert:marker});
  }
  return changed(state,dispatch,edits);
};
export const toggleQuote:StateCommand=({state,dispatch})=>{
  if(!ready(state))return false;const lines=selectedLines(state);if(lines.some(line=>literal(state,line.to)))return false;
  const active=lines.every(line=>parts(line.text).leading.includes('>'));
  return changed(state,dispatch,lines.map(line=>{const indent=/^[ \t]*/.exec(line.text)![0].length,mark=/^>[ \t]?/.exec(line.text.slice(indent))?.[0]??'';
    return {from:line.from+indent,to:line.from+indent+(active?mark.length:0),insert:active?'':'> '};}));
};
export const toggleInline=(kind:InlineFormat):StateCommand=>({state,dispatch})=>{
  if(!ready(state)||state.selection.ranges.some(range=>literal(state,range.from)))return false;
  const active=state.selection.ranges.every(range=>!!inlineNode(state,range,kind));
  const edits=new Map<string,{from:number;to:number;insert:string}>(),wrapped=new Map<number,string>();
  const add=(from:number,to:number,insert='')=>edits.set(from+':'+to+':'+insert,{from,to,insert});
  for(const range of state.selection.ranges){
    const node=inlineNode(state,range,kind);
    if(node&&node.firstChild&&node.lastChild){if(active){add(node.firstChild.from,node.firstChild.to);add(node.lastChild.from,node.lastChild.to);}continue;}
    let before=delimiters[kind],after=before;
    if(kind==='code'){
      const text=state.sliceDoc(range.from,range.to),runs=text.match(/`+/g)??[];
      before=after='`'.repeat(runs.reduce((length,run)=>Math.max(length,run.length),0)+1);
      if(/^`|`$/.test(text)){before+=' ';after=' '+after;}
    }
    wrapped.set(range.from,before);
    if(range.empty)add(range.from,range.to,before+after);else{add(range.from,range.from,before);add(range.to,range.to,after);}
  }
  const changes=state.changes([...edits.values()].sort((a,b)=>a.from-b.from||a.to-b.to));
  const selection=EditorSelection.create(state.selection.ranges.map(range=>{
    if(wrapped.has(range.from))return range.empty?EditorSelection.cursor(changes.mapPos(range.from,-1)+wrapped.get(range.from)!.length):
      EditorSelection.range(changes.mapPos(range.anchor,range.anchor===range.from?1:-1),changes.mapPos(range.head,range.head===range.to?-1:1));
    return range.map(changes);
  }),state.selection.mainIndex);
  dispatch(state.update({changes,selection,userEvent:'input.format',annotations:isolateHistory.of('full'),scrollIntoView:true}));return true;
};
export const insertLink=(image=false,label='Link text'):StateCommand=>({state,dispatch})=>{
  if(!ready(state)||literal(state,state.selection.main.from))return false;
  const result=state.changeByRange(range=>{
    const existing=ancestor(state,range.from,image?/^Image$/:/^Link$/),url=existing?.getChild('URL');
    if(url&&existing!.to>=range.to)return {range:EditorSelection.range(url.from,url.to)};
    const text=state.sliceDoc(range.from,range.to),isURL=/^https?:\/\/\S+$/.test(text),caption=(isURL?label:text||label).replace(/[\\[\]]/g,'\\$&');
    const before=(image?'!':'')+'['+caption+'](',target=isURL?text:'https://',insert=before+target+')';
    return {changes:{from:range.from,to:range.to,insert},range:EditorSelection.range(range.from+before.length,range.from+before.length+target.length)};
  });
  dispatch(state.update({...result,userEvent:'input.format',annotations:isolateHistory.of('full'),scrollIntoView:true}));return true;
};
export const insertBlock=(text:string,offset=0,length=0):StateCommand=>({state,dispatch})=>{
  if(!ready(state)||literal(state,state.selection.main.head))return false;
  const range=state.selection.main,line=state.doc.lineAt(range.to),at=line.text.trim()?line.to:line.from,prefix=line.text.trim()?'\n\n':'';
  dispatch(state.update({changes:{from:at,insert:prefix+text+'\n\n'},selection:EditorSelection.single(at+prefix.length+offset,at+prefix.length+offset+length),
    userEvent:'input.format',annotations:isolateHistory.of('full'),scrollIntoView:true}));return true;
};
export const toggleCodeBlock:StateCommand=({state,dispatch})=>{
  if(!ready(state))return false;const range=state.selection.main,node=literal(state,range.from);
  if(node?.name==='CodeBlock'){const first=state.doc.lineAt(node.from),last=state.doc.lineAt(node.to);return changed(state,dispatch,[{from:first.from,to:last.to,insert:state.sliceDoc(first.from,last.to).replace(/^(?: {4}|\t)/gm,'')}]);}
  if(node){
    const marks=node.getChildren('CodeMark'),first=marks[0],last=marks.length>1?marks.at(-1):null;
    const start=state.doc.lineAt(first.from),end=last?state.doc.lineAt(last.from):null;
    const bodyStart=Math.min(state.doc.length,start.to+1),bodyEnd=end?end.from:node.to;
    let text=state.sliceDoc(bodyStart,bodyEnd).replace(/\n$/,'');
    const container=state.sliceDoc(start.from,node.from);
    if(container&&text.startsWith(container))text=text.slice(container.length);
    else if(container&&/^\s*[-+*] |^\s*\d+[.)] /.test(container))text=text.replace(new RegExp('^ {0,'+container.length+'}'),'');
    return changed(state,dispatch,[{from:node.from,to:node.to,insert:text}]);
  }
  if(literal(state,range.from))return false;
  const first=state.doc.lineAt(range.from),last=state.doc.lineAt(range.empty?range.to:Math.max(range.from,range.to-1));
  const text=state.sliceDoc(first.from,last.to),runs=text.match(/`+/g)??[],fence='`'.repeat(runs.reduce((length,run)=>Math.max(length,run.length),2)+1);
  const insert=fence+'\n'+text+'\n'+fence;
  dispatch(state.update({changes:{from:first.from,to:last.to,insert},selection:EditorSelection.single(first.from+fence.length+1),
    userEvent:'input.format',annotations:isolateHistory.of('full'),scrollIntoView:true}));return true;
};
export const insertFootnote:StateCommand=({state,dispatch})=>{
  if(!ready(state)||literal(state,state.selection.main.head))return false;
  const source=state.doc.toString(),used=new Set([...source.matchAll(/\[\^(\d+)\]/g)].map(match=>match[1]));let id=1;while(used.has(String(id)))id++;
  const at=state.selection.main.to,reference='[^'+id+']',prefix=at===source.length?'\n\n':source.endsWith('\n\n')?'':source.endsWith('\n')?'\n':'\n\n',definition=prefix+reference+': ';
  const changes=state.changes(at===state.doc.length?[{from:at,insert:reference+definition}]:[{from:at,insert:reference},{from:state.doc.length,insert:definition}]);
  dispatch(state.update({changes,selection:EditorSelection.single(changes.newLength),userEvent:'input.format',annotations:isolateHistory.of('full'),scrollIntoView:true}));return true;
};
