import type {EditorView} from 'codemirror';

export interface SourceRange {from:number;to:number;top:number;height:number}
const clamp=(value:number,min:number,max:number)=>Math.max(min,Math.min(max,value));
const highlights=new WeakMap<HTMLElement,()=>void>();
export function highlightPosition(element:HTMLElement,top=0,height=element.getBoundingClientRect().height){
  highlights.get(element)?.();
  const clear=()=>{if(highlights.get(element)!==clear)return;window.clearTimeout(timer);highlights.delete(element);delete element.dataset.rfCaret;element.style.removeProperty('--rf-caret-top');element.style.removeProperty('--rf-caret-height');};
  const timer=window.setTimeout(clear,900);highlights.set(element,clear);
  element.dataset.rfCaret='true';element.style.setProperty('--rf-caret-top',top+'px');element.style.setProperty('--rf-caret-height',height+'px');
  return clear;
}
export function rangeAtLine<T extends SourceRange>(ranges:T[],line:number):T|undefined {
  let found:T|undefined,distance=Infinity;
  for(const range of ranges){
    const next=line<range.from?range.from-line:line>=range.to?line-range.to+1:0;
    if(next<distance||next===distance&&range.to-range.from<(found!.to-found!.from)) {found=range;distance=next;}
  }
  return found;
}
// shortcut: transformed Markdown uses block interpolation; add exact offsets when a real view needs them.
export function offsetForLine(ranges:SourceRange[],line:number):number|undefined {
  const range=rangeAtLine(ranges,line);
  return range&&range.top+range.height*clamp((line-range.from)/Math.max(1,range.to-range.from),0,1);
}
export function lineForOffset(ranges:SourceRange[],offset:number):number|undefined {
  let found:SourceRange|undefined,distance=Infinity;
  for(const range of ranges){
    const next=Math.max(range.top-offset,offset-range.top-range.height,0);
    if(next<distance||next===distance&&range.height<(found?.height??Infinity)){found=range;distance=next;}
  }
  return found&&found.from+(found.to-found.from)*clamp((offset-found.top)/Math.max(1,found.height),0,1);
}

function textRect(element:HTMLElement,offset:number):DOMRect|null {
  const walker=element.ownerDocument.createTreeWalker(element,NodeFilter.SHOW_TEXT);
  let remaining=offset,node:Node|null;
  while((node=walker.nextNode())){
    const text=node.textContent??'';
    if(remaining<=text.length&&text.length){
      const range=element.ownerDocument.createRange(),start=Math.min(remaining,text.length-1);
      range.setStart(node,start);range.setEnd(node,Math.min(text.length,start+((text.codePointAt(start)??0)>0xffff?2:1)));
      return Array.from(range.getClientRects()).find(rect=>rect.height>0)??null;
    }
    remaining-=text.length;
  }
  return null;
}
function exactAnchor(editor:EditorView,element:HTMLElement){
  const from=Number(element.dataset.rfSourceFrom),to=Number(element.dataset.rfSourceTo);
  return Number.isSafeInteger(from)&&Number.isSafeInteger(to)&&from>=0&&to>from&&to<=editor.state.doc.length&&
    editor.state.doc.sliceString(from,to)===element.textContent?{element,from,to}:null;
}
function previewCaret(editor:EditorView,preview:HTMLElement,position:number){
  for(const element of preview.querySelectorAll<HTMLElement>('[data-rf-source-from]')){
    const anchor=exactAnchor(editor,element);
    if(anchor&&position>=anchor.from&&position<=anchor.to){
      const rect=textRect(element,position-anchor.from);if(rect)return {element,rect};
    }
  }
  return null;
}
function sourceAtPreviewPoint(editor:EditorView,preview:HTMLElement,x:number,y:number){
  const doc=preview.ownerDocument,caret=doc.caretPositionFromPoint?.(x,y),fallback=caret?null:doc.caretRangeFromPoint?.(x,y);
  const node=caret?.offsetNode??fallback?.startContainer,offset=caret?.offset??fallback?.startOffset;
  if(!node||offset===undefined||!preview.contains(node))return null;
  const element=(node.nodeType===Node.ELEMENT_NODE?node as Element:node.parentElement)?.closest<HTMLElement>('[data-rf-source-from]');
  if(!element)return null;
  const anchor=exactAnchor(editor,element);if(!anchor)return null;
  const prefix=doc.createRange();prefix.selectNodeContents(element);prefix.setEnd(node,offset);
  const position=anchor.from+prefix.toString().length;
  const rect=textRect(element,position-anchor.from);
  return position<=anchor.to&&rect?{position,rect}:null;
}

export function connectSplitScroll(editor:EditorView,preview:HTMLElement,rail:HTMLElement){
  const source=editor.scrollDOM,content=preview.firstElementChild!,spacer=rail.firstElementChild as HTMLElement;
  let frame=0,motion=0,active=true,leader:HTMLElement=source,clearHighlight=()=>{};
  const targets=new WeakMap<HTMLElement,number>();
  const blocks=()=>Array.from(content.querySelectorAll<HTMLElement>('[data-rf-source-line]')).map(element=>{
    const rect=element.getBoundingClientRect();
    return {element,from:Number(element.dataset.rfSourceLine),to:Number(element.dataset.rfSourceEnd),
      top:rect.top-preview.getBoundingClientRect().top+preview.scrollTop,height:rect.height};
  }).filter(range=>range.height>0);
  const setScroll=(element:HTMLElement,top:number,maximum=element.scrollHeight-element.clientHeight)=>{
    const next=clamp(top,0,maximum);
    if(Math.abs(element.scrollTop-next)<1)return;
    targets.set(element,next);element.scrollTop=next;
  };
  const sourceLine=()=>{
    const y=Math.max(0,source.scrollTop-editor.documentPadding.top),block=editor.lineBlockAtHeight(y);
    return editor.state.doc.lineAt(block.from).number-1+clamp((y-block.top)/Math.max(1,block.height),0,1);
  };
  const sourceOffset=(line:number)=>{
    const row=clamp(Math.floor(line)+1,1,editor.state.doc.lines),block=editor.lineBlockAt(editor.state.doc.line(row).from);
    return block.top+(line-Math.floor(line))*block.height+editor.documentPadding.top;
  };
  const refineSource=(position:number,viewportOffset:number)=>{
    const epoch=motion;
    editor.requestMeasure({key:rail,read:()=>{
      const rect=active&&epoch===motion&&position<=editor.state.doc.length?editor.coordsAtPos(position):null;
      if(!rect)return null;
      const sourceMax=source.scrollHeight-source.clientHeight,previewMax=preview.scrollHeight-preview.clientHeight,railMax=rail.scrollHeight-rail.clientHeight;
      const top=clamp(source.scrollTop+rect.top-source.getBoundingClientRect().top-viewportOffset,0,sourceMax);
      return {top,sourceMax,railMax,railTop:sourceMax>=previewMax?top:preview.scrollTop};
    },write:measured=>{if(measured&&active&&epoch===motion){setScroll(source,measured.top,measured.sourceMax);setScroll(rail,measured.railTop,measured.railMax);}}});
  };
  const sync=()=>{
    frame=0;
    const anchors=blocks(),sourceMax=source.scrollHeight-source.clientHeight,previewMax=preview.scrollHeight-preview.clientHeight;
    const longest=sourceMax>=previewMax?source:preview;
    spacer.style.height=Math.max(source.scrollHeight,preview.scrollHeight)+'px';
    if(leader===rail){setScroll(longest,rail.scrollTop);leader=longest;}
    if(leader===preview){
      const line=lineForOffset(anchors,preview.scrollTop);
      if(preview.scrollTop<=0)setScroll(source,0);
      else if(preview.scrollTop>=previewMax-1)setScroll(source,sourceMax);
      else{
        const bounds=preview.getBoundingClientRect(),point=sourceAtPreviewPoint(editor,preview,bounds.left+24,bounds.top+1);
        if(point){
          const row=editor.state.doc.lineAt(point.position),block=editor.lineBlockAt(point.position);
          setScroll(source,block.top+(point.position-row.from)/Math.max(1,row.length)*block.height+editor.documentPadding.top);
          refineSource(point.position,point.rect.top-bounds.top);
        }else if(line!==undefined)setScroll(source,sourceOffset(line));
      }
    }else{
      const bounds=source.getBoundingClientRect(),position=editor.posAtCoords({x:editor.contentDOM.getBoundingClientRect().left+1,y:bounds.top+1});
      const point=position===null?null:previewCaret(editor,preview,position),caret=position===null?null:editor.coordsAtPos(position);
      const top=point&&caret?point.rect.top-preview.getBoundingClientRect().top+preview.scrollTop-(caret.top-bounds.top):offsetForLine(anchors,sourceLine());
      if(source.scrollTop<=0)setScroll(preview,0);
      else if(source.scrollTop>=sourceMax-1)setScroll(preview,previewMax);
      else if(top!==undefined)setScroll(preview,top);
    }
    setScroll(rail,longest.scrollTop);
  };
  const schedule=()=>{if(!frame)frame=requestAnimationFrame(sync);};
  const onScroll=(event:Event)=>{
    const element=event.currentTarget as HTMLElement,expected=targets.get(element);targets.delete(element);
    if(expected!==undefined&&Math.abs(expected-element.scrollTop)<1)return;
    motion++;leader=element;schedule();
  };
  const onWheel=(event:WheelEvent)=>{
    if(event.ctrlKey||Math.abs(event.deltaX)>Math.abs(event.deltaY)||!event.deltaY)return;
    const longest=source.scrollHeight-source.clientHeight>=preview.scrollHeight-preview.clientHeight?source:preview;
    const delta=event.deltaY*(event.deltaMode===1?20:event.deltaMode===2?longest.clientHeight:1);
    event.preventDefault();motion++;leader=longest;setScroll(longest,longest.scrollTop+delta);schedule();
  };
  for(const element of [source,preview])element.addEventListener('wheel',onWheel,{passive:false});
  for(const element of [source,preview,rail])element.addEventListener('scroll',onScroll,{passive:true});
  const observer=new ResizeObserver(schedule);observer.observe(content);observer.observe(source);observer.observe(preview);
  schedule();
  return {
    reveal(position:number){
      motion++;
      const line=editor.state.doc.lineAt(position).number-1,point=previewCaret(editor,preview,position),ranges=blocks();
      const parent=point?.element.closest<HTMLElement>('[data-rf-source-line]');
      const range=ranges.find(range=>range.element===parent)??rangeAtLine(ranges,line);
      if(!range)return;
      const top=point?point.rect.top-preview.getBoundingClientRect().top+preview.scrollTop:offsetForLine(ranges,line);
      clearHighlight();
      const height=Math.min(range.height,parseFloat(getComputedStyle(range.element).lineHeight)||28);
      clearHighlight=highlightPosition(range.element,clamp((top??range.top)-range.top,0,range.height-height),height);
      if(top!==undefined)setScroll(preview,top-preview.clientHeight*.25);
    },
    destroy(){active=false;cancelAnimationFrame(frame);clearHighlight();observer.disconnect();
      for(const element of [source,preview,rail])element.removeEventListener('scroll',onScroll);
      for(const element of [source,preview])element.removeEventListener('wheel',onWheel);
    },
  };
}
