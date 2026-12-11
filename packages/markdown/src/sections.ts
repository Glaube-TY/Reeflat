import {translate} from '../../i18n/messages.mts';
import {StateEffect,StateField,type EditorState} from '@codemirror/state';
import {EditorView,WidgetType} from '@codemirror/view';
import {codeFolding,foldEffect,unfoldEffect,foldedRanges,foldService} from '@codemirror/language';
import {createIcon} from '../../../sdk/plugin/icons.js';
import {markdownHeadings,type Heading} from './structure.ts';
export const foldOutline=StateEffect.define<{from?:number;folded:boolean}>();
export const sections=StateField.define<{headings:Heading[];folded:Set<number>;outline:Set<number>}>({
 create:state=>({headings:markdownHeadings(state.doc.toString()),folded:new Set(),outline:new Set()}),
 update(value,transaction){
  let headings=value.headings,folded=value.folded,outline=value.outline;
  if(transaction.docChanged){headings=markdownHeadings(transaction.newDoc.toString());outline=new Set([...outline].map(from=>transaction.changes.mapPos(from,1)).filter(from=>headings.some(heading=>heading.from===from)));}
  for(const effect of transaction.effects)if(effect.is(foldOutline)){
   if(effect.value.from===undefined)outline=new Set(effect.value.folded?headings.filter((heading,index)=>(headings[index+1]?.level??0)>heading.level).map(heading=>heading.from):[]);
   else{outline=new Set(outline);if(effect.value.folded)outline.add(effect.value.from);else outline.delete(effect.value.from);}
  }
  if(headings!==value.headings||foldedRanges(transaction.startState)!==foldedRanges(transaction.state)){
   folded=new Set();foldedRanges(transaction.state).between(0,transaction.newDoc.length,(from)=>{const heading=headings.find(heading=>heading.from<=from&&heading.end>from);if(heading)folded.add(heading.from);});
  }
  return headings===value.headings&&folded===value.folded&&outline===value.outline?value:{headings,folded,outline};
 }
});
export function sectionRange(state:EditorState,heading:Heading){
 // Preserve the separator before a following heading; at EOF include every remaining character.
 return {from:state.doc.lineAt(Math.max(heading.from,heading.end-1)).to,to:heading.to===state.doc.length?heading.to:heading.to-1};
}
export const sectionFolding=[
 foldService.of((state,from,to)=>{const heading=state.field(sections,false)?.headings.find(heading=>heading.from>=from&&heading.from<=to);return heading&&heading.end<heading.to?sectionRange(state,heading):null;}),
 codeFolding({placeholderDOM(view,open){const button=view.dom.ownerDocument.createElement('button');button.type='button';button.textContent='…';button.dataset.rfPart='markdown-fold';button.setAttribute('aria-label',translate(view.contentDOM.lang, "markdown.expandContent"));button.onclick=event=>{if(!view.composing)open(event);};return button;}})
];
export function sectionButton(view:EditorView,from:number,locale=view.contentDOM.lang){
 const value=view.state.field(sections),heading=value.headings.find(heading=>heading.from===from)!,folded=value.folded.has(from),button=view.dom.ownerDocument.createElement('button');
 button.type='button';button.className='rf-markdown-section-toggle';button.dataset.rfFold=String(from);button.disabled=view.composing;
 button.setAttribute('aria-expanded',String(!folded));button.setAttribute('aria-label',translate(locale, folded ? "markdown.expandSection" : "markdown.foldSection", [heading.text]));button.title=button.getAttribute('aria-label')!;
 button.append(createIcon(folded?'reeflat-chevron-right':'reeflat-chevron-down',{size:14,document:button.ownerDocument}));
 button.onmousedown=event=>event.preventDefault();
 button.onclick=event=>{event.stopPropagation();const current=view.state.field(sections),heading=current.headings.find(heading=>heading.from===from);if(view.composing||!heading||heading.end>=heading.to)return;let range=sectionRange(view.state,heading);const folded=current.folded.has(from);if(folded)foldedRanges(view.state).between(range.from,range.from,(start,to)=>{if(start===range.from)range={from:start,to};});view.dispatch({effects:(folded?unfoldEffect:foldEffect).of(range)});};
 return button;
}
export class SectionToggle extends WidgetType{
 constructor(readonly from:number,readonly folded:boolean,readonly text:string,readonly locale:string){super();}
 eq(other:SectionToggle){return other.from===this.from&&other.folded===this.folded&&other.text===this.text&&other.locale===this.locale;}
 toDOM(view:EditorView){return sectionButton(view,this.from,this.locale);}
 ignoreEvent(){return true;}
}
