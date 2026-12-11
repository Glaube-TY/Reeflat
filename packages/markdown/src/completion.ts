import {translate} from '../../i18n/messages.mts';
import {autocompletion,closeCompletion,completionStatus,startCompletion,pickedCompletion,type Completion,type CompletionSource} from '@codemirror/autocomplete';
import {EditorSelection,type EditorState} from '@codemirror/state';
import {ViewPlugin,showTooltip,getTooltip,tooltips,type EditorView,type ViewUpdate} from '@codemirror/view';
import {syntaxTree} from '@codemirror/language';
import {isolateHistory} from '@codemirror/commands';
import {registerLayer,layerContainer,notify} from '../../../sdk/plugin/ui.js';
import {validWikiTarget} from './wikilinks';

export interface WikiCompletionProvider {
  search:(query:string,signal:AbortSignal)=>Promise<{id:string;label:string;detail:string}[]>;
  resolve:(id:string)=>Promise<string>;
}
export function wikiCompletionRange(state:EditorState){
  const selection=state.selection.main;if(!selection.empty||state.selection.ranges.length!==1)return null;
  const line=state.doc.lineAt(selection.head),at=selection.head-line.from,before=line.text.slice(0,at);
  const from=Math.max(before.lastIndexOf('[['),before.lastIndexOf('【【'));if(from<0)return null;
  const prefix=line.text.slice(0,from),query=before.slice(from+2);
  if(/[!\[【]$/.test(prefix)||/(?<!\\)\[(?:\\.|[^\[\]\\])*$/.test(prefix)||(prefix.match(/\\+$/)?.[0].length??0)%2||query.length>256||/[\[\]【】|#^]/.test(query))return null;
  const closer=line.text.startsWith('[[',from)?']]':'】】',close=line.text.indexOf(closer,at);
  const inside=line.text.slice(from+2,close<0?at:close);if(/[\[\]【】#^]/.test(inside))return null;
  const pipe=inside.indexOf('|'),alias=pipe<0?'':inside.slice(pipe>0&&inside[pipe-1]==='\\'?pipe-1:pipe);
  for(let node=syntaxTree(state).resolveInner(selection.head,-1);node;node=node.parent!)
    if(/^(?:FencedCode|CodeBlock|InlineCode|HTMLBlock)$/.test(node.name)||node.name==='Link'&&node.from<line.from+from)return null;
  return {from:line.from+from,to:line.from+(close<0?at:close+2),query:query.trim(),alias};
}

export function wikiCompletions(provider:WikiCompletionProvider,zh:boolean,enabled:()=>boolean){
  const failure=()=>notify(translate(zh, "markdown.unableToReadTheTargetNoteYourInput"),{tone:'error',key:'wiki-completion'});
  const source:CompletionSource=async context=>{
    const range=wikiCompletionRange(context.state);if(!enabled()||!range)return null;
    const controller=new AbortController();context.addEventListener('abort',()=>controller.abort(),{onDocChange:true});
    try{
      const rows=await provider.search(range.query,controller.signal);if(context.aborted)return null;
      return {from:range.from+2,to:context.pos,filter:false,options:rows.map(row=>({label:row.label,detail:row.detail,
        apply:(view:EditorView,completion:Completion)=>{
          const expected=view.state.doc,current=wikiCompletionRange(view.state);if(!enabled()||!current||view.composing||view.state.readOnly)return;
          closeCompletion(view);
          void provider.resolve(row.id).then(target=>{
            if(!view.dom.isConnected||!enabled())return;
            if(view.state.doc!==expected||view.composing||view.state.readOnly||JSON.stringify(wikiCompletionRange(view.state))!==JSON.stringify(current)){
              notify(translate(zh, "markdown.yourInputChangedSelectTheTargetNoteAgain"),{key:'wiki-completion'});return;
            }
            if(!validWikiTarget(target))throw Error('Invalid target');
            const insert='[['+target+current.alias+']]';
            view.dispatch({changes:{from:current.from,to:current.to,insert},selection:EditorSelection.single(current.from+insert.length),
              userEvent:'input.complete',scrollIntoView:true,annotations:[pickedCompletion.of(completion),isolateHistory.of('full')]});
          }).catch(failure);
        }}))};
    }catch{if(!context.aborted&&!controller.signal.aborted)failure();return null;}
  };
  // CodeMirror owns the tooltip and caret; the platform owns outside-click/Escape and layer order.
  const layer=ViewPlugin.define(view=>{
    let handle:ReturnType<typeof registerLayer>|undefined,element:HTMLElement|undefined,disposed=false;
    const sync=()=>{
      if(disposed)return;
      const dom=view.state.facet(showTooltip).map(tooltip=>tooltip&&getTooltip(view,tooltip)?.dom).find(dom=>dom?.classList.contains('rf-wiki-completion'))??undefined;
      if(element===dom)return;handle?.dispose();element=dom;handle=dom?registerLayer(dom,{topLayer:true,returnFocus:false,contains:target=>target instanceof Node&&view.dom.contains(target),onDismiss:()=>{closeCompletion(view);}}):undefined;
      if(dom)view.requestMeasure();
    };
    const request=()=>queueMicrotask(sync);request();
    queueMicrotask(()=>{if(!disposed&&enabled()&&view.hasFocus&&wikiCompletionRange(view.state))startCompletion(view);});
    return {update(update:ViewUpdate){request();if(update.selectionSet&&!update.docChanged||update.focusChanged&&view.hasFocus)queueMicrotask(()=>{
      if(!disposed&&view.hasFocus&&!view.composing&&!view.state.readOnly&&completionStatus(view.state)===null&&wikiCompletionRange(view.state))startCompletion(view);
    });},destroy(){disposed=true;handle?.dispose();}};
  });
  return [autocompletion({override:[source],icons:false,tooltipClass:()=> 'rf-wiki-completion'}),tooltips({parent:layerContainer(),position:'fixed'}),layer];
}
