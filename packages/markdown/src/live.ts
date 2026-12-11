import {StateEffect,StateField,type EditorState,type Range} from '@codemirror/state';
import {Decoration,EditorView,WidgetType,type DecorationSet} from '@codemirror/view';
import {foldedRanges} from '@codemirror/language';
import {previewBlocks,previewLimit,checklistItems,type PreviewBlock} from './preview';
import {sections,sectionButton,SectionToggle} from './sections';

class PreviewWidget extends WidgetType {
  constructor(readonly block:PreviewBlock,readonly folded:boolean|undefined,readonly locale:string){super();}
  eq(other:PreviewWidget){return this.block.from===other.block.from&&this.block.to===other.block.to&&this.block.html===other.block.html&&this.folded===other.folded&&this.locale===other.locale;}
  toDOM(view:EditorView){
    const element=view.dom.ownerDocument.createElement('div');
    element.className='rf-markdown-live-block rf-markdown-preview-content';
    element.dataset.rfSourceFrom=String(this.block.from);element.dataset.rfSourceTo=String(this.block.to);
    element.innerHTML=this.block.html;
    if(this.folded!==undefined){const heading=element.firstElementChild!;heading.setAttribute('aria-label',heading.textContent??'');heading.prepend(sectionButton(view,this.block.from,this.locale));}
    element.addEventListener('mousedown',event=>{
      if(event.button!==0||event.shiftKey||event.ctrlKey||event.metaKey||event.altKey||!(event.target instanceof Element)||event.target.closest('a[href],input,button,label,[data-rf-table-column]'))return;
      // Keep table/code scrollbars usable; ordinary content clicks reveal the original block.
      const target=event.target as HTMLElement,box=target.getBoundingClientRect();
      if(event.clientX>=box.left+target.clientWidth&&target.scrollHeight>target.clientHeight||event.clientY>=box.top+target.clientHeight&&target.scrollWidth>target.clientWidth)return;
      event.preventDefault();
      const line=event.target.closest<HTMLElement>('[data-rf-source-line]')?.dataset.rfSourceLine;
      const anchor=line===undefined?this.block.from:Math.max(this.block.from,Math.min(this.block.to,view.state.doc.line(Math.min(view.state.doc.lines,Number(line)+1)).from));
      view.dispatch({selection:{anchor},effects:liveFocus.of(true)});view.focus();
    });
    for(const image of element.querySelectorAll('img'))image.addEventListener('load',()=>view.requestMeasure(),{once:true});
    return element;
  }
  ignoreEvent(){return true;}
}

export const liveFocus=StateEffect.define<boolean>();
function decorate(state:EditorState,blocks:PreviewBlock[],focused:boolean,locale:string):DecorationSet {
  const info=state.field(sections),folded=foldedRanges(state),decorations:Range<Decoration>[]=[];
  for(const block of blocks){
    let hidden=false;folded.between(block.from,block.to,(from,to)=>{if(from<block.to&&to>block.from)hidden=true;});if(hidden)continue;
    const heading=info.headings.find(heading=>heading.from===block.from&&heading.end<heading.to),collapsed=heading?info.folded.has(heading.from):undefined;
    if(!focused||!state.selection.ranges.some(range=>range.from<=block.to&&range.to>=block.from))decorations.push(Decoration.replace({widget:new PreviewWidget(block,collapsed,locale),block:true}).range(block.from,block.to));
    else{
      if(heading){decorations.push(Decoration.line({class:'rf-markdown-fold-heading'}).range(heading.from),Decoration.widget({widget:new SectionToggle(heading.from,!!collapsed,heading.text,locale),side:-1}).range(heading.from));}
      for(const task of block.tasks??[])if(task.checked&&task.textFrom<task.to)decorations.push(Decoration.mark({class:'rf-markdown-task-completed'}).range(task.textFrom,task.to));
    }
  }
  return Decoration.set(decorations,true);
}

export function livePreview(docId:string,locale:'zh'|'en'='en'){
  return StateField.define<{blocks:PreviewBlock[];decorations:DecorationSet;focused:boolean}>({
    create(state){const blocks=state.doc.length<=previewLimit?previewBlocks(state.doc.toString(),docId,!state.readOnly,locale):[];return {blocks,decorations:decorate(state,blocks,false,locale),focused:false};},
    update(value,transaction){
      const accessChanged=transaction.startState.readOnly!==transaction.state.readOnly;
      const focused=transaction.effects.reduce((focused,effect)=>effect.is(liveFocus)?effect.value:focused,value.focused);
      if(!transaction.docChanged&&!transaction.selection&&!accessChanged&&focused===value.focused&&transaction.startState.field(sections,false)===transaction.state.field(sections,false)&&foldedRanges(transaction.startState)===foldedRanges(transaction.state))return value;
      const blocks=transaction.docChanged||accessChanged?(transaction.newDoc.length<=previewLimit?previewBlocks(transaction.newDoc.toString(),docId,!transaction.state.readOnly,locale):[]):value.blocks;
      return {blocks,decorations:decorate(transaction.state,blocks,focused,locale),focused};
    },
    provide:field=>EditorView.decorations.from(field,value=>value.decorations),
  });
}

export function sourceChecklist(){
  const decorate=(state:EditorState)=>Decoration.set(checklistItems(state.doc.toString()).filter(task=>task.checked&&task.textFrom<task.to).map(task=>Decoration.mark({class:'rf-markdown-task-completed'}).range(task.textFrom,task.to)),true);
  return StateField.define<DecorationSet>({create:decorate,update:(value,transaction)=>transaction.docChanged?decorate(transaction.state):value,provide:field=>EditorView.decorations.from(field)});
}
