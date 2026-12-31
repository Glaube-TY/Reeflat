import {Commands,Button} from "../ShellControls";
import {showForm,showChoices} from "../FormRequests";
import { fontScale, keymap, List, computed, untracked, Image, View, Text, Scroll, signal, effect, cleanup, type ViewRef, type ListRef } from "nsh";
import {Editor as Surface,type EditorChange,type EditorRef,type TextViewImage} from "nsh/base";
import {fileDropTarget,clipboardPicture,needsPicker} from "../FileInput";
import {feedback} from "../Notifications";
import {documentText} from "./session";
import {livePreview,toggleTask} from "./live";
import {Input,Switch} from "../FormControls";
import type { JSX } from "nsh/jsx-runtime";
import {appearanceTokens as tokens,semanticIcons} from "../native-appearance";
import { icons } from "../icons";
import { translate,type Language } from "../language";
import { sharedDraft } from "../adapters";
import type {MarkdownEditorOptions,MarkdownEditorProfile,EditorMode} from "../editor-options";
import {Preview,previewCache,bodyType} from "./preview";
import {TextMergeReview} from "./MergeReview";
import {BlockDirectory,floorIndex,type BlockSpan} from "./structure";
import {RowHeights,mapReadingAnchor,type ReadingAnchor} from "./scroll";
import {documentHistory,codePoints,snapshotSpan} from "./revisions";
import {replaceSource,type Change,type RawEdit,type Selection} from "./source";
import {formatImage,imageDimension,imageSpans,type MarkdownImage} from "./image-format";
import {toggleFormat,headingLevel,link,fence,insertBlock,listFormat,quoteFormat,indentLines} from "./formatting";
import {changeTable,markdownTables,tableCellAt,type TableAction} from "./tables";
import {footnote} from "./references";
import {chooseWiki,wikiQuery} from "./completion";


const modeIcons={source:"reeflat-square-code",live:"reeflat-notes",preview:"reeflat-eye",split:"reeflat-split"} as const;
const modeNames={source:"markdown.sourceMode",live:"markdown.livePreview",preview:"markdown.previewMode",split:"markdown.splitView"};
type Action={label:string;checked?:boolean;icon?:keyof typeof icons;disabled?:boolean;run:()=>void};
let nextMenuNumber=0;

type StreamWindow={id:string;revision?:string|number;start:number;before?:boolean;after?:boolean;complete?:boolean;catalog?:BlockDirectory;points?:number;definitions?:ReadonlyMap<string,string>;
  headings?:readonly {from:number;end:number;to:number;level:number;text:string}[]};
export type MarkdownHandle={position:()=>readonly unknown[];mode:()=>EditorMode;insert:(text:string)=>boolean;foldOutline:(folded:boolean)=>void;navigate:(from:number)=>void;viewport:()=>Promise<ReturnType<typeof readingState>|undefined>};
function readingState(anchor:ReadingAnchor,offset:number,height:number,viewport:number,reason:string){
  return {...anchor,scroll:offset,height,viewport,reason};
}
export type EditorTools={resetToken?:string|number;embedded?:boolean;touch?:boolean;readingInset?:number;bind?:(actions:MarkdownHandle)=>void;
 headerControls?:()=>JSX.Element;tools?:()=>JSX.Element;status?:()=>JSX.Element;
 visible?:boolean;count?:false|((value:number)=>JSX.Element);modeTarget?:(render:()=>JSX.Element)=>void;outlineTarget?:(render:()=>JSX.Element)=>void;
 outlineQuery?:string;onOutlineNavigate?:()=>void;onSave?:()=>void;onFiles?:(files:File[],reselect:boolean,tooLarge:boolean)=>void;
 onHoverLink?:(target:string,origin:ViewRef,enter:boolean)=>void};
export interface SharedEditorProps extends EditorTools {
  stream?:StreamWindow;onWindowEdge?:(edge:"before"|"after",anchor:number)=>void;
  fontSize?:number;lineHeight?:number;maxRows?:number;countEnabled?:boolean;onFind?:()=>void;onNavigate?:(absolute:number)=>void;
  source:string; onChange:(next:string)=>void; label:string;
  onAdopt?:(value:string)=>void;onDiverge?:(local:string,displayed:string,pending:string)=>void;
  onFocusChange?:(focused:boolean)=>void;
  readOnly?:boolean;profile?:MarkdownEditorProfile;options?:MarkdownEditorOptions;locale?:Language;
  onCompositionChange?:(active:boolean)=>void;onLink?:(target:string,wiki?:boolean)=>void;
  image?:(image:TextViewImage)=>JSX.Element;
  completions?:(query:string)=>Promise<readonly {target:string;label:string}[]>;
}
export function Editor(props:SharedEditorProps){
  return untracked(()=><EditorDocument {...props}/>);
}
function EditorDocument(props:SharedEditorProps){
  const text=(key:string)=>translate(props.locale??"en",key);
  const profile=()=>props.profile??"full", toolbar=()=>props.options?.toolbar??profile()!=="input";
  const sizing=()=>props.maxRows===undefined?"flex-1":"shrink";
  const requested=signal<EditorMode>(profile()==="input"?"source":"live");
  const source=signal(props.source), composition=signal(false);
  const document=signal(documentText(source(),props.stream?.start));
  const selection=signal<Selection>({anchor:document().start,head:document().start});
  const headings=signal(false),draft=sharedDraft(props.source);
  const review=signal<{base:string;local:string;latest:string}|undefined>(undefined);
  const desired=():EditorMode=>props.options?.mode??(profile()==="input"?"source":profile()!=="full"&&requested()==="split"?"live":requested());
  const hasFocus=signal(false);
  const mode=computed<EditorMode>(previous=>(composition()||hasFocus())&&previous?previous:desired());
  const editable=()=>!props.readOnly&&!composition()&&!review()&&mode()!=="preview";
  const prepared=props.stream?.catalog;
  const history=documentHistory(),directory=signal(prepared?.source===source()?prepared:new BlockDirectory(source()));
  const showCount=computed(()=>props.countEnabled!==false&&props.count!==false&&(!!props.count||profile()==="full"));
  const count=signal(0);
  effect(()=>count.set(showCount()?untracked(()=>props.stream?.catalog?.source===source()?props.stream.points??codePoints(source()):codePoints(source())):0));
  let windowInfo=props.stream,readingOnly=props.readOnly,parked:Selection|undefined;
  const origin=()=>windowInfo?.start??0;
  const transition=signal<BlockDirectory|undefined>();
  const references=(value:string)=>directory().references(value,props.stream?.definitions);
  const typography=computed(()=>bodyType(props.fontSize,props.lineHeight));
  const metric=(pane:string)=>{
    const {fontFamily,fontSize,lineHeight}=typography();
    return [mode(),pane,width,fontFamily,fontSize,lineHeight,fontScale()].join("|");
  };
  const cache=previewCache();
  let prefetchFrame=0;
  function prefetch(catalog:{length:number;at:(i:number)=>BlockSpan},first:number,last:number){
    const ticket=revision;
    cancelAnimationFrame(prefetchFrame);
    function slice(){
      if(!alive||ticket!==revision||props.visible===false)return;
      const end=Math.min(first+3,catalog.length,last+1);
      while(first<end){
        const row=catalog.at(first++);
        cache(row.source,false,references(row.source));
      }
      if(first<=last&&first<catalog.length)prefetchFrame=requestAnimationFrame(slice);
    }
    prefetchFrame=requestAnimationFrame(slice);
  }
  const scrollHeights=new RowHeights();
  let width=0,anchor:ReadingAnchor|undefined;
  let focusEditor:EditorRef|undefined,trigger:ViewRef|undefined,splitScroll:ListRef|undefined;
  let scrollOwner:"source"|"preview"|undefined,scrollFrame=0,scrollTicket=0;
  let releaseKeys:(()=>void)|undefined;
  let alive=true,revision=0,focused=false;
  function claim(pane:"source"|"preview"){
    scrollOwner=pane;scrollTicket++;cancelAnimationFrame(scrollFrame);
  }
  function synchronize(pane:"source"|"preview",transfer:(ticket:number)=>void){
    if(mode()!=="split"||composition()||scrollOwner!==pane)return;
    cancelAnimationFrame(scrollFrame);
    const ticket=scrollTicket;
    scrollFrame=requestAnimationFrame(()=>{
      if(alive&&mode()==="split"&&!composition()&&ticket===scrollTicket&&scrollOwner===pane)transfer(ticket);
    });
  }
  let pointer=false,inertia=false,settling=0,gesture=0,readingFrame=0,restoreFrame=0;
  let scroll=0,viewport=0,height=0,reason="",direction=0,loadedEdge="";
  const busy=()=>!alive||props.visible===false||composition()||pointer||inertia||!!settling;
  function user(pane:"source"|"preview"){
    claim(pane);gesture++;direction=0;reason="";cancelAnimationFrame(restoreFrame);
  }
  function settleScroll(){
    cancelAnimationFrame(settling);
    settling=requestAnimationFrame(()=>{settling=0;edgeAtRest();});
  }
  function releaseScroll(){
    cancelAnimationFrame(settling);settling=0;
    pointer=inertia=false;direction=0;scrollOwner=undefined;scrollTicket++;
  }
  function contact(pane:"source"|"preview"){
    return {
      onTouchStartCapture:()=>{pointer=true;user(pane);},
      onTouchEndCapture:()=>{pointer=false;if(scrollOwner===pane)settleScroll();},
      onTouchCancelCapture:releaseScroll,
      onWheel:()=>{user(pane);settleScroll();},
      onScrollDragStart:()=>{
        pointer=true;user(pane);
      },
      onScrollDragEnd:()=>{pointer=false;},
      onMomentumStart:()=>{inertia=true;user(pane);},
      onMomentumEnd:()=>{inertia=false;},
      onScrollEnd:()=>{if(scrollOwner===pane){cancelAnimationFrame(settling);settling=0;inertia=pointer=false;edgeAtRest();}}
    };
  }
  function reader(){
    return mode()==="preview"||mode()==="split"&&scrollOwner==="preview"?splitScroll:undefined;
  }
  async function reading(){
    const list=reader(),catalog=directory();
    if(!list){
      const visible=await focusEditor?.visibleRange();
      if(!visible||!alive||catalog!==directory())return;
      const offset=document().offset(visible.start);
      anchor={version:catalog.version,id:catalog.block(offset)?.id??0,offset,inside:0,y:0};
      return readingState(anchor,scroll,height,viewport,reason);
    }
    const position=await list?.measureScrollPosition();
    if(!position||!alive||transition()||list!==reader()||catalog!==directory()||position.index>=catalog.length)return;
    const row=catalog.at(position.index),size=scrollHeights.get(row,metric("preview"));
    const inside=size?Math.floor(Math.min(1,Math.max(0,position.offset/size))*(row.to-row.from)):0;
    anchor={version:catalog.version,id:row.id,offset:row.from,inside,y:-position.offset};
    return readingState(anchor,scroll,height,viewport,reason);
  }
  function keepPosition(afterSplice=false){
    const saved=anchor,ticket=gesture;
    if(!saved||busy())return;
    cancelAnimationFrame(restoreFrame);
    const restore=async()=>{
      const list=reader(),visible=directory();
      if(!list||!visible.length||busy()||ticket!==gesture)return;
      const row=Math.max(0,visible.index(saved.offset+saved.inside)),position=await list.measureScrollPosition();
      if(!position||busy()||ticket!==gesture||reader()!==list||saved.version!==directory().version)return;
      if(position.index===row&&Math.abs(position.offset+saved.y)<.25)return;
      reason="anchor";list.scrollToIndex({index:row,viewOffset:saved.y,animated:false});
    };
    if(afterSplice)void Promise.resolve().then(restore);
    else restoreFrame=requestAnimationFrame(restore);
  }
  function scrolled(pane:"source"|"preview",event:{offset:{y:number};contentSize:{height:number};size:{height:number}}){
    if(mode()==="split"&&scrollOwner!==pane)return;
    const next=event.offset.y;
    if(next!==scroll&&reason==="")direction=Math.sign(next-scroll);
    scroll=next;height=event.contentSize.height;viewport=event.size.height;
    cancelAnimationFrame(readingFrame);
    readingFrame=requestAnimationFrame(()=>{if(alive&&props.visible!==false){void reading();if(pane==="source"&&scrollOwner===pane)settleScroll();}});
    synchronize(pane,pane==="preview"?movedPreview:movedSource);
  }
  function edgeAtRest(){
    if(!direction||busy()||!props.onWindowEdge||!windowInfo||reason)return;
    if(direction<0&&scroll<viewport)void loadEdge("before");
    else if(direction>0&&height-scroll<=2*viewport)void loadEdge("after");
    else loadedEdge="";
  }
  async function loadEdge(edge:"before"|"after"){
    const window=windowInfo,ticket=revision,movement=scrollTicket;
    if(!window?.[edge]||!props.onWindowEdge||busy()||reason||direction!==(edge==="after"?1:-1))return;
    const request=window.start+":"+edge;
    if(loadedEdge===request)return;
    loadedEdge=request;
    const position=await reading();
    if(!position||ticket!==revision||window!==windowInfo||busy()||reason||movement!==scrollTicket||direction!==(edge==="after"?1:-1)){
      if(loadedEdge===request)loadedEdge="";
      return;
    }
    props.onWindowEdge(edge,position.offset+position.inside);
  }
  cleanup(()=>{releaseScroll();cancelAnimationFrame(readingFrame);cancelAnimationFrame(restoreFrame);});
  let lastMetric="";
  effect(()=>{
    const layout=metric("body");
    if(lastMetric&&layout!==lastMetric)untracked(keepPosition);
    lastMetric=layout;
  });
  function place(reveal=false){
    const ticket=revision;
    void Promise.resolve().then(()=>{
      if(!alive||ticket!==revision||composition()||!focusEditor)return;
      const {anchor,head}=selection(),view=document();
      focusEditor.setSelections([{anchor:view.position(anchor),head:view.position(head)}]);
      if(reveal)focusEditor.revealPosition(view.position(head),true);
      schedule();
    });
  }
  function replace(next:string,edits?:RawEdit[],shift=0){
    const before=source();
    if(before===next&&!shift&&document().start===Number(!origin()&&next.startsWith("\uFEFF")))return;
    revision++;scrollTicket++;
    document.set(documentText(next,origin()));
    schedule();
    if(shift){
      const slide=directory().slide(next,shift);
      if(slide&&slide.shared!==directory()&&slide.shared!==slide.next){
        transition.set(slide.shared);
        void Promise.resolve().then(()=>{if(alive&&transition()===slide.shared)transition.set(undefined);});
      }
      if(showCount())count.set(codePoints(next));
      directory.set(slide?.next??new BlockDirectory(next));source.set(next);
      return;
    }
    const batch=edits??[snapshotSpan(before,next)];
    const first=batch[0],last=batch[batch.length-1];
    const end=last.from+last.removed.length;
    const span=batch.length===1?first:{from:first.from,removed:before.slice(first.from,end),inserted:next.slice(first.from,end+next.length-before.length)};
    if(showCount()){
      const points=!edits&&windowInfo?.catalog?.source===next?windowInfo.points:undefined;
      count.set(points??count()+codePoints(span.inserted)-codePoints(span.removed));
    }
    const catalog=new BlockDirectory(next,directory(),span,!edits?windowInfo?.catalog:undefined);
    const above=anchor&&first.from<anchor.offset;
    for(let i=batch.length-1;anchor&&i>=0;i--){
      const edit=batch[i];
      anchor=mapReadingAnchor(anchor,catalog.version,edit.from,edit.removed.length,edit.inserted.length);
    }
    directory.set(catalog);source.set(next);
    if(above)keepPosition(true);
  }
  function acceptSource(next:string|undefined){
    if(next===undefined)return;
    history.reset();parked=undefined;
    replace(next);
    props.onAdopt?.(next);
  }
  let transfer=0,identity=props.resetToken;
  effect(()=>{
    const ticket=++transfer;
    if(props.visible===false)return;
    const incoming=props.source,window=props.stream,readOnly=props.readOnly,token=props.resetToken;
    if(token!==identity||window?.id!==windowInfo?.id){
      identity=token;
      untracked(()=>{
        releaseScroll();focusEditor?.blur();
        draft.resolve(incoming);draft.focus(false);draft.composition(false);
        composition.set(false);focused=false;hasFocus.set(false);review.set(undefined);
        history.reset();parked=anchor=undefined;gesture++;direction=0;loadedEdge="";
        windowInfo=window;readingOnly=readOnly;
        replace(incoming);
        const start=document().start;
        selection.set({anchor:start,head:start});place();
        focusEditor?.setScrollOffset({x:0,y:0});
      });
      return;
    }
    if(composition())return;
    const receive=()=>{
      if(ticket!==transfer||!alive)return;
      const held=review();
      if(held){if(held.latest!==incoming)review.set({...held,latest:incoming});return;}
      const prior=windowInfo,wasReading=readingOnly;
      windowInfo=window;readingOnly=readOnly||!!window&&wasReading&&window.complete!==true;
      if(prior&&window&&prior.id===window.id&&prior.revision===window.revision&&
        (prior.start!==window.start||wasReading&&source()!==incoming&&incoming.startsWith(source()))){
        const shift=prior.start-window.start,priorAnchor=anchor,previous=selection();
        const where=(offset:number)=>Math.max(0,Math.min(incoming.length,offset+shift));
        const absolute=parked??{anchor:previous.anchor+prior.start,head:previous.head+prior.start};
        const next={anchor:where(absolute.anchor-prior.start),head:where(absolute.head-prior.start)};
        parked=next.anchor+window.start!==absolute.anchor||next.head+window.start!==absolute.head?absolute:undefined;
        direction=0;loadedEdge="";
        draft.resolve(incoming);
        replace(incoming,undefined,shift);
        selection.set(next);
        if(shift&&!parked)place();
        if(shift&&priorAnchor){
          anchor={...priorAnchor,version:directory().version,offset:where(priorAnchor.offset)};
          if(reader())keepPosition(true);
          else focusEditor?.revealLineAtTop(document().position(anchor.offset).line);
        }
        return;
      }
      acceptSource(draft.receive(incoming));
    };
    if(window&&windowInfo&&window.id===windowInfo.id)void Promise.resolve().then(receive);
    else untracked(receive);
  });
  cleanup(()=>{
    alive=false;releaseKeys?.();cancelAnimationFrame(prefetchFrame);focusEditor?.blur();cancelAnimationFrame(scrollFrame);
    props.modeTarget?.(()=>null);props.outlineTarget?.(()=>null);
  });
  function publish(next:string,edits:RawEdit[],record=true){
    if(record&&next!==source())history.record(edits,origin());
    replace(next,edits);
    const matched=draft.snapshot().pending===next;
    const conflict=draft.input(next,history.canRedo());
    if(matched)props.onAdopt?.(next);
    if(!conflict){props.onChange(next);return;}
    if(props.onDiverge)props.onDiverge(next,conflict.displayed,conflict.pending);
    else review.set({base:conflict.displayed,local:next,latest:conflict.pending});
  }
  function resolveConflict(held:NonNullable<ReturnType<typeof review>>){
    return <Scroll smoothWheel class="flex-1"><TextMergeReview base={held.base} local={held.local} remote={held.latest} locale={props.locale??"en"} canApply={!props.readOnly}
     onApply={async value=>{
       if(review()!==held||props.source!==held.latest||props.readOnly)throw Error("changed");
       draft.resolve(held.latest);props.onAdopt?.(held.latest);review.set(undefined);publish(value,[{from:0,removed:source(),inserted:value}]);
     }}/></Scroll>;
  }
  const capture=computed(()=>{
    const view=document(),token=props.resetToken,window=props.stream;
    const ticket=revision;
    return (event:EditorChange)=>{
      if(!alive||!editable()||props.visible===false||event.value===view.value)return;
      if(token!==identity||token!==props.resetToken||window?.id!==windowInfo?.id||window?.start!==windowInfo?.start)return;
      const current=view===document()&&ticket===revision&&window?.revision===windowInfo?.revision;
      const result=current?view.edited(event):undefined;
      if(!result){
        review.set({base:source(),local:event.value,latest:props.source});
        return;
      }
      publish(result.source,result.edits);
      const committed=revision;
      void Promise.resolve().then(()=>{if(alive&&committed===revision)complete(result.source);});
    };
  });
  function complete(next:string){
    if(!trigger||composition())return;
    if(props.completions&&wikiQuery(next,selection().head))void suggestions(trigger);
    else if(profile()==="full"&&/(^|\n)\/$/.test(next.slice(Math.max(0,selection().head-2),selection().head))&&!literal()){
      const cursor=selection().head;
      void menu([...paragraph(),...lists().slice(0,3),...insert()].map(action=>({...action,run:()=>{
        if(source()!==next||composition())return;
        apply(replaceSource(next,cursor-1,cursor,""),true);action.run();
      }})),trigger);
    }
  }
  function apply(change?:Change,holdFocus=false,record=true){
    if(!change||!editable())return;
    publish(change.source,change.edits,record);
    selection.set(change.selection);
    place();
    if(!holdFocus)focusEditor?.focus();
  }
  function replay(forward:boolean){
    if(editable())apply(history.move(source(),forward,origin()),false,false);
  }
  function menu(actions:Action[],origin?:ViewRef){
    if(composition()||!origin)return;
    showChoices(origin,"markdown-options-"+(++nextMenuNumber),196,close=><>
      {actions.map(action=><Button label={action.label} variant="ghost" alignStart selected={action.checked} disabled={action.disabled}
       icon={action.icon} press={()=>{close();if(alive&&props.visible!==false&&!composition())action.run();}}/>)}
    </>);
  }
  function choices(icon:keyof typeof icons,label:string,actions:()=>Action[],disabled:boolean,dropdown=true){
    return <Commands source="button" locale={props.locale??"en"} disabled={disabled} items={()=>actions().map(action=>({...action,press:action.run}))}>
     <View role="button" accessibilityLabel={label} disabled={disabled} class="flex-row items-center justify-center"
      style={{height:props.touch?48:32,width:props.touch?48:dropdown?46:32,borderRadius:6,opacity:disabled?.45:1}} hoverStyle={{backgroundColor:tokens()["row-hover-bg"]}} focusVisibleStyle={{outlineWidth:1,outlineColor:tokens().accent}}>
      <Image src={semanticIcons()[icon]} style={{width:16,height:16,tintColor:tokens()["button-text"]}}/>
      {dropdown&&<Image src={semanticIcons()["reeflat-chevron-down"]} style={{width:10,height:12,tintColor:tokens()["text-secondary"]}}/>}
     </View>
    </Commands>;
  }
  function button(icon:keyof typeof icons,label:string,action:(origin:ViewRef)=>void,disabled=false,dropdown=false){
    let origin:ViewRef;
    return <View ref={node=>origin=node} class="flex-row items-center justify-center" style={{height:props.touch?44:32,gap:2,width:props.touch?44:dropdown?(icon==="reeflat-list"?42:46):32,borderRadius:6,opacity:disabled?.45:1}} hoverStyle={{backgroundColor:tokens()["row-hover-bg"]}} focusVisibleStyle={{outlineWidth:1,outlineColor:tokens().accent}} role="button" focusable accessibilityLabel={label} disabled={disabled} onPress={()=>action(origin)}>
      <Image src={semanticIcons()[icon]} style={{width:16,height:16,tintColor:tokens()["button-text"]}}/>{dropdown&&<Image src={semanticIcons()["reeflat-chevron-down"]} style={{width:icon==="reeflat-list"?10:12,height:12,tintColor:tokens()["text-secondary"]}}/>}</View>;
  }
  const divider=()=><View style={{width:1,height:20,marginHorizontal:2,backgroundColor:tokens()["border-soft"]}}/>;
  async function movedSource(){
    const ticket=scrollTicket,visible=await focusEditor?.visibleRange();
    if(!visible||!alive||ticket!==scrollTicket||!splitScroll||!directory().length)return;
    const offset=document().offset(visible.start),index=Math.max(0,directory().index(offset)),row=directory().at(index);
    const size=scrollHeights.get(row,metric("preview"))??0;
    splitScroll.scrollToIndex({index,viewOffset:-size*Math.max(0,offset-row.from)/Math.max(1,row.to-row.from),animated:false});
  }
  async function movedPreview(ticket:number){
    const location=await reading();
    if(!alive||!location||ticket!==scrollTicket||scrollOwner!=="preview")return;
    const position=document().position(location.offset+location.inside);
    if(position.column)focusEditor?.revealPosition(position,false);
    else focusEditor?.revealLineAtTop(position.line);
  }
  const layout=signal<ReturnType<typeof livePreview>>();
  let layoutFrame=0,plan=0,hovered:string|undefined;
  function hover(target?:string){
    if(target===hovered||!trigger)return;
    if(hovered)props.onHoverLink?.(hovered,trigger,false);
    hovered=target;
    if(target)props.onHoverLink?.(target,trigger,true);
  }
  let lastView="";
  function schedule(){
    cancelAnimationFrame(layoutFrame);
    const ticket=++plan;
    layoutFrame=requestAnimationFrame(async()=>{
      if(!alive||mode()!=="live"||props.visible===false)return;
      const range=await focusEditor?.visibleRange();
      if(!range||!alive||ticket!==plan)return;
      const {anchor,head}=selection(),view=document();
      const start=view.position(Math.min(anchor,head));
      const first=hasFocus()?start.line:-1;
      const last=hasFocus()?view.position(Math.max(anchor,head)).line:-1;
      const offset=view.lines[start.line]+start.column;
      const key=(preview:ReturnType<typeof livePreview>)=>{
        const inMarker=first>=0&&preview.hits.some(item=>item.task!==undefined&&item.from<=offset&&offset<item.to);
        return [revision,first,last,inMarker,range.start.line,range.end.line,Math.floor(range.start.column/512)].join("/");
      };
      const current=layout();
      if(current&&lastView===key(current))return;
      const palette={...typography(),accent:tokens().accent,muted:tokens()["text-muted"],stone:tokens()["border-soft"]};
      const next=livePreview(view,directory(),range,[first,last,start.column],palette,props.stream?.definitions);
      for(const block of next.blocks){
        const row=next.previews.get(block.id)!;
        block.height=scrollHeights.get(row,metric("block"))??block.height;
      }
      lastView=key(next);
      layout.set(next);
    });
  }
  effect(()=>{
    const show=mode()==="live"&&props.visible!==false;
    typography();tokens();props.stream?.definitions;
    lastView="";
    if(!show){plan++;layout.set(undefined);hover();}
    else schedule();
  });
  effect(()=>{
    if(props.visible===false||mode()==="preview"||review()){releaseScroll();focusEditor?.blur();}
  });
  cleanup(()=>{plan++;cancelAnimationFrame(layoutFrame);hover();});
  function hit(offset:number){
    return layout()?.hits.find(item=>item.from<=offset&&offset<item.to);
  }
  function sourceField(){
    return <Surface class={sizing()} maxRows={props.maxRows} testID="markdown-input" value={document().value} ref={node=>{focusEditor=node;schedule();}}
      readOnly={props.readOnly||mode()==="preview"||!!review()} accessibilityLabel={props.label} placeholder={props.options?.placeholder}
      lineNumbers={false} folding={false} autoClose={false} autoIndent={false} indentGuides={false} activeLine={false}
      highlighting={false} softWrap scrollBeyondLastLine={false} fontFamily={typography().fontFamily} fontSize={typography().fontSize} lineHeight={typography().lineHeight}
      styles={{content:{paddingRight:14,color:tokens()["editor-text"],backgroundColor:tokens()["editor-bg"]},caret:{backgroundColor:tokens().accent}}}
      decorations={layout()?.decorations} blocks={layout()?.blocks} renderBlock={block=>{
        const currentRow=computed(()=>layout()?.previews.get(block.id));
        const content=(row:BlockSpan|undefined)=>row?
          <View style={{maxWidth:"100%",flexShrink:0,padding:6,borderRadius:8,backgroundColor:tokens()["border-soft"]}}
            onLayout={event=>{
              const measured=Math.min(440,Math.ceil(event.bounds.size.height)+8);
              if(measured>20&&alive&&currentRow()===row&&scrollHeights.set(row,metric("block"),measured)&&measured!==block.height){
                lastView="";schedule();
              }
            }}>{preview(row)}</View>:null;
        return <View style={{height:block.height,alignItems:"flex-start",overflow:"hidden",paddingVertical:4}}>
          {content(currentRow())}
        </View>;
      }}
      onHover={event=>{const item=hit(event.offset);hover(item?.wiki?item.link:undefined);}} onHoverEnd={()=>hover()}
      onTextPress={event=>{
        const item=hit(event.offset);
        if(!item)return;
        if(item.task!==undefined&&editable()){
          apply(toggleTask(source(),item.task),true);
        }else if(item.link)props.onLink?.(item.link,item.wiki);
      }}
      onPaste={({files,uris,tooLarge})=>{
        if(canAttach()&&(files.length||tooLarge.length||uris.length))props.onFiles?.(files,!files.length&&!!uris.length,!!tooLarge.length||needsPicker(files));
      }}
      onChange={capture()}
      onSelectionChange={event=>{
        const range=event.selections.at(-1);
        if(!alive||!range)return;
        const anchor=document().offset(range.anchor),head=document().offset(range.head);
        if(selection().anchor!==anchor||selection().head!==head){parked=undefined;selection.set({anchor,head});schedule();}
      }}
      onScroll={event=>{scrolled("source",event);schedule();}}
      onFocus={()=>{
        if(!alive)return;
        focused=true;hasFocus.set(true);claim("source");schedule();
        releaseKeys?.();
        releaseKeys=keymap.bind({"mod+z":()=>replay(false),"mod+shift+z":()=>replay(true),"mod+y":()=>replay(true)},
          {when:"always",forFocus:true,overFocused:true,repeat:false});
        draft.focus(true);props.onFocusChange?.(true);
      }}
      onBlur={()=>{
        if(!alive)return;
        releaseKeys?.();releaseKeys=undefined;releaseScroll();focused=false;hasFocus.set(false);schedule();
        acceptSource(draft.focus(false));props.onFocusChange?.(false);
      }} onCompositionChange={event=>{
        if(!alive)return;
        composition.set(event.composing);acceptSource(draft.composition(event.composing));props.onCompositionChange?.(event.composing);
      }}/>;
  }
  function preview(row:BlockSpan){
    const {from,source:value}=row;
    function valid(){
      const live=directory().block(from);
      return alive&&props.visible!==false&&live?.id===row.id&&source().slice(from,row.to)===value;
    }
    return <Preview cache={cache} source={value} fontSize={props.fontSize} lineHeight={props.lineHeight} definitions={references(value)} onHoverLink={props.onHoverLink} onTask={(offset,checked)=>{
      if(props.readOnly||composition()||!valid()||offset>=value.length)return;
      const change=replaceSource(source(),from+offset,from+offset+1,checked?"x":" ");
      if(mode()==="preview")publish(change.source,change.edits);else apply(change,true);
    }} onLink={props.onLink} image={props.image}
    onImageContext={(image,origin)=>{if(valid())void openImage({...image,from:image.from+from,to:image.to+from},origin);}}/>;
  }
  const modes=()=>profile()==="full"?(["live","source","preview","split"] as const):(["live","source","preview"] as const);
  const selectedBlock=computed(()=>directory().block(selection().head));
  const literal=()=>selectedBlock()?.kind==="codeBlock"&&selection().head<=selectedBlock()!.to;
  const paragraph=()=>Array.from({length:7},(_,level):Action=>({
    label:text(level?"markdown.heading"+level:"markdown.paragraph"),
    icon:level?("reeflat-heading-"+level) as keyof typeof icons:"reeflat-pilcrow",
    disabled:literal()&&level!==0,
    run:()=>apply(headingLevel(source(),selection(),level)),
  }));
  const lists=():Action[]=>[
    ...(["bullet","ordered","task"] as const).map((kind,index):Action=>({
      label:text(["markdown.bulletList","markdown.numberedList","markdown.taskList"][index]),
      icon:(["reeflat-list","reeflat-list-ordered","reeflat-square-check"] as const)[index],
      run:()=>apply(listFormat(source(),selection(),kind)),
    })),
    {label:text("markdown.indent"),icon:"reeflat-arrow-up-wide-narrow",run:()=>apply(indentLines(source(),selection(),false))},
    {label:text("markdown.outdent"),icon:"reeflat-arrow-up-wide-narrow",run:()=>apply(indentLines(source(),selection(),true))},
  ];
  const canAttach=()=>alive&&props.visible!==false&&!!props.onFiles&&editable();
  const dropTarget=fileDropTarget(()=>props.locale??"en",canAttach,(files,pick)=>props.onFiles?.(files,pick,false),()=>props.resetToken);
  async function pastePicture(){
    if(!canAttach())return;
    const before=revision,document=props.resetToken,cursor=selection();
    const valid=()=>canAttach()&&document===props.resetToken&&before===revision&&cursor===selection();
    try{
      const file=await clipboardPicture();
      if(!valid())return;
      if(file)props.onFiles?.([file],false,false);
      else feedback.show(text("markdown.emptyClipboard"),{tone:"warning"});
    }catch{if(valid())feedback.show(text("markdown.invalidClipboard"),{tone:"error"});}
  }
  const insert=():Action[]=>{
   const column=text("markdown.column1"), title=text("markdown.column2"), phrase=text("markdown.text2");
   return [
    {label:text("markdown.codeBlock"),icon:"reeflat-square-code",run:()=>apply(fence(source(),selection()))},
    {label:text("markdown.table"),icon:"reeflat-table",disabled:literal(),run:()=>apply(insertBlock(source(),selection(),"| "+column+" | "+title+" |\n| --- | --- |\n| "+phrase+" | "+phrase+" |",2,column.length))},
    {label:text("markdown.horizontalRule"),icon:"reeflat-minus",disabled:literal(),run:()=>apply(insertBlock(source(),selection(),"---"))},
    ...props.onFiles?[{label:text("markdown.pastePicture"),icon:"reeflat-image" as const,disabled:literal(),run:()=>void pastePicture()}]:[],
    {label:text("markdown.webImage"),icon:"reeflat-image",disabled:literal(),run:()=>apply(link(source(),selection(),"",true,text("markdown.imageDescription")))},
    {label:text("markdown.footnote"),icon:"reeflat-notes",disabled:literal(),run:()=>apply(footnote(source(),Math.max(selection().anchor,selection().head)))},
   ];
  };
  const cell=computed(()=>{
    const row=selectedBlock();if(!row||row.kind!=="table")return;
    const match=tableCellAt(row.source,selection().head-row.from);
    return match?{...match,from:row.from}:undefined;
  });
  function tableMenu(origin:ViewRef){
    const selected=cell();if(!selected)return;
    const table=markdownTables(source()).find(candidate=>candidate.from===selected.from);
    if(!table)return;
    const labels=["insertRowAbove","insertRowBelow","deleteRow","insertColumnLeft","insertColumnRight","deleteColumn","alignLeft","alignCenter","alignRight","defaultAlignment"];
    void menu((["row-before","row-after","row-delete","column-before","column-after","column-delete","left","center","right","none"] as TableAction[]).map((action,index)=>({
      label:text("markdown."+labels[index]),
      disabled:action==="row-delete"&&(selected.row===0||table.rows.length<=2)||action==="column-delete"&&table.align.length<=1,
      run:()=>apply(changeTable(source(),selected.from,selected.row,selected.column,action)),
    })),origin);
  }
  async function tableCellEditor(origin:ViewRef){
    const selected=cell();if(!selected||!editable())return;
    const value=markdownTables(source()).find(candidate=>candidate.from===selected.from)?.rows[selected.row]?.[selected.column];
    const area=await origin.measure();if(value===undefined||!area)return;
    const key="markdown-cell-"+(++nextMenuNumber);
    const buffer=signal(value);let cellComposing=false;
    const update=(value:string)=>{buffer.set(value);if(cellComposing)return;apply(changeTable(source(),selected.from,selected.row,selected.column,"cell",value),true);};
    showForm({key,anchor:origin,
     beforeClose:()=>!cellComposing,returnFocus:()=>focusEditor?.focus(),content:()=><Input
       accessibilityLabel={text("markdown.cellMarkdown")} value={buffer()}
       readonly={!editable()&&!cellComposing}
       onCompositionChange={event=>{cellComposing=event.composing;if(!cellComposing)update(buffer());}}
       onChange={event=>update(event.value)}/>});
  }
  function changeImage(original:MarkdownImage,patch:Partial<Pick<MarkdownImage,"width"|"height"|"align">>,holdFocus=false){
   const current=imageSpans(source()).find(image=>image.from===original.from&&image.src===original.src);
   if(!current||!editable())return;
   apply(replaceSource(source(),current.from,current.to,formatImage({...current,...patch})),holdFocus);
  }
  async function resizeImage(original:MarkdownImage,origin:ViewRef){
   const area=await origin.measure();if(!area||!editable())return;
   const ratio=original.width&&original.height?original.width/original.height:0;
   const proportional=signal(true);
   const entry=()=>imageSpans(source()).find(image=>image.from===original.from&&image.src===original.src);
   const allowed=()=>!!entry()&&editable();
   function size(dimension:"width"|"height",value:string){
    const next=imageDimension(value);if(value!==""&&next===undefined)return;
    const patch={ [dimension]:next };
    if(next&&ratio>0&&proportional()){
     const other=Math.max(1,Math.round(dimension==="width"?next/ratio:next*ratio));
     if(other>32768)return;
     patch[dimension==="width"?"height":"width"]=other;
    }
    changeImage(original,patch,true);
   }
   showForm({key:"markdown-image-size-"+(++nextMenuNumber),
     anchor:origin,returnFocus:()=>origin.focus(),content:()=><View role="group" style={{width:264,padding:16,gap:12,borderRadius:10,borderWidth:1,borderColor:tokens().border,backgroundColor:tokens().surface}} accessibilityLabel={text("markdown.imageSize")}>
      <Text style={{fontWeight:600,fontSize:14,color:tokens().text}}>{text("markdown.imageSize")}</Text>
      {(["width","height"] as const).map(dimension=>{
       const title=text(dimension==="width"?"markdown.imageWidthPixels":"markdown.imageHeightPixels");
       return <View style={{paddingHorizontal:12}}><Text style={{fontSize:14,color:tokens().text}}>{title}</Text><Input style={{height:36,paddingHorizontal:12,borderRadius:6,borderWidth:1,borderColor:tokens().border,color:tokens().text}} readonly={!allowed()} accessibilityLabel={title} placeholder={text("markdown.auto")}
         value={String(entry()?.[dimension]??"")} onChange={event=>size(dimension,event.value)}/></View>;
      })}
      <View class="flex-row items-center" style={{gap:8}}><Switch accessibilityLabel={text("markdown.keepProportions")} disabled={!ratio} checked={proportional()} onChange={event=>proportional.set(event.checked)}/><Text style={{fontSize:14,color:tokens().text}}>{text("markdown.keepProportions")}</Text></View>
      <View role="button" focusable disabled={!allowed()} onPress={()=>changeImage(original,{width:undefined,height:undefined},true)}><Text style={{fontSize:14,color:tokens().accent}}>{text("markdown.resetSize")}</Text></View>
     </View>});
  }
  async function openImage(image:MarkdownImage,origin:ViewRef){
   if(profile()!=="full"||!toolbar()||mode()==="source"||!editable())return;
   await menu([
    ...(["left","center","right"] as const).map(align=>({label:text("markdown.align"+align[0].toUpperCase()+align.slice(1)),run:()=>changeImage(image,{align})})),
    {label:text("markdown.resizeImage"),icon:"reeflat-image",run:()=>void resizeImage(image,origin)},
   ],origin);
  }
  async function suggestions(origin:ViewRef){
    const query=wikiQuery(source(),selection().head);if(!query||!props.completions)return;
    const snapshot=source(),cursor=selection(),ticket=revision;
    const valid=()=>alive&&focused&&props.visible!==false&&ticket===revision&&selection()===cursor&&editable();
    const found=await props.completions(query.query).catch(()=>[]);
    if(!valid()||!found.length)return;
    await menu(found.map(item=>({label:item.label,run:()=>{if(alive&&props.visible!==false&&ticket===revision&&selection()===cursor&&editable())apply(chooseWiki(snapshot,cursor.head,item.target));}})),origin);
  }
  const folded=signal(new Set<number>());
  const all=computed(()=>{
    const outline=props.stream?.headings;
    return outline?outline.map((heading,i)=>({...heading,id:heading.from,children:!!outline[i+1]&&outline[i+1].level>heading.level})):directory().headings();
  });
  const current=computed(()=>all()[floorIndex(all().length,i=>all()[i].from<=selection().head+(props.stream?.headings?props.stream.start:0))]?.id);
  const visibleHeadings=computed(()=>{
    const query=props.outlineQuery?.trim().toLowerCase();
    if(query)return all().filter(heading=>heading.text.toLowerCase().includes(query));
    if(!folded().size)return all();
    let hiddenUntil=0;
    return all().filter(heading=>{
      if(heading.from<hiddenUntil)return false;
      if(folded().has(heading.id))hiddenUntil=heading.to;
      return true;
    });
  });
  function navigate(from:number){
    if(!alive||composition()||from<0||from>source().length)return;
    parked=undefined;
    selection.set({anchor:Math.max(document().start,from),head:Math.max(document().start,from)});
    props.onOutlineNavigate?.();
    reason="navigate";
    if(mode()==="preview"&&directory().length){
      const index=Math.max(0,directory().index(from)),row=directory().at(index);
      const size=scrollHeights.get(row,metric("preview"))??0;
      splitScroll?.scrollToIndex({index,viewOffset:-size*Math.max(0,from-row.from)/Math.max(1,row.to-row.from),animated:false});
    }else{
      claim("source");place(true);focusEditor?.focus();
    }
  }
  props.bind?.({mode,navigate,viewport:reading,position:()=>[source(),selection().anchor,selection().head,composition()],insert(text){
    if(!editable())return false;
    const {anchor,head}=selection();
    apply(replaceSource(source(),Math.min(anchor,head),Math.max(anchor,head),text));return true;
  },foldOutline:fold=>folded.set(new Set(fold?all().map(heading=>heading.id):[]))});
  function toggleHeading(id:number){
    const next=new Set(folded());if(!next.delete(id))next.add(id);folded.set(next);
  }
  function outline(){
    const target=()=>props.touch?44:32;
    return <List smoothWheel viewport={props.outlineTarget?"parent":"own"} style={{maxHeight:props.outlineTarget?undefined:240}} estimatedItemSize={target()} each={visibleHeadings()} keyExtractor={heading=>String(heading.id)}>{heading=>
     <View class="flex-row items-center" style={{paddingLeft:(heading().level-1)*12,minHeight:target(),borderRadius:6,backgroundColor:current()===heading().id?tokens()["accent-soft"]:"transparent"}}>
      {heading().children?button(folded().has(heading().id)?"reeflat-chevron-right":"reeflat-chevron-down",heading().text,()=>toggleHeading(heading().id)):<View style={{width:target()}}/>}
      <View class="flex-1 justify-center" style={{minHeight:target()}} role="button" focusable onPress={()=>props.stream?.headings&&props.onNavigate?props.onNavigate(heading().from):navigate(heading().from)}><Text style={{color:current()===heading().id?tokens().accent:tokens().text,numberOfLines:1,textOverflow:"ellipsis"}}>{heading().text}</Text></View>
     </View>}</List>;
  }
  const modeButton=()=>choices(modeIcons[mode()],text(modeNames[mode()]),()=>modes().map(value=>({label:text(modeNames[value]),checked:value===mode(),icon:modeIcons[value],disabled:composition(),run:()=>{focusEditor?.blur();requested.set(value);}})),composition(),false);
  const undoButtons=()=><>
   {button("reeflat-undo",text("markdown.undo"),()=>replay(false),!editable()||!history.canUndo())}
   {button("reeflat-redo",text("markdown.redo"),()=>replay(true),!editable()||!history.canRedo())}
  </>;
  const keyOf=(row:BlockSpan)=>String(row.id);
  const edges={
    onLoadMoreAtStart:()=>void loadEdge("before"),loadMoreAtStartThreshold:1,
    onLoadMore:()=>void loadEdge("after"),loadMoreThreshold:1
  };
  function measuredCell(item:()=>BlockSpan){
    const pane="preview";
    let view:ViewRef;
    const identity=computed(()=>item().id);
    effect(()=>{
      const id=identity(),key=metric(pane);
      if(props.visible===false||!view||scrollHeights.get(untracked(item),key)!==undefined)return;
      let bound=true;
      cleanup(()=>bound=false);
      void view.measure().then(frame=>{
        if(bound&&alive&&frame&&id===identity()&&key===metric(pane))scrollHeights.set(item(),key,frame.bounds.size.height);
      });
    });
    return <View ref={node=>view=node} style={{paddingBottom:12}} onLayout={event=>scrollHeights.set(item(),metric("preview"),event.bounds.size.height)}>
      {preview(item())}
    </View>;
  }
  function previewList(split:boolean){
    return <View class="flex-1" style={split?{paddingTop:12,paddingHorizontal:18,borderLeftWidth:1,borderColor:tokens()["border-soft"]}:{}}>
      <List smoothWheel class="flex-1" testID="markdown-preview" ref={node=>splitScroll=node} accessibilityLabel={text("markdown.markdownPreview")} each={transition()??directory()} onPrefetch={({first,last})=>prefetch(directory(),first,last)} keyExtractor={keyOf} estimatedItemSize={52}
       {...contact("preview")} {...edges} onScroll={event=>scrolled("preview",event)}
       onContentSizeChange={event=>{if(reader()===splitScroll)height=event.size.height;}}>
       {item=>measuredCell(item)}
      </List>
    </View>;
  }
  props.modeTarget?.(()=>props.embedded?<View class="flex-row items-center" style={{gap:4}}>{undoButtons()}{modeButton()}</View>:modeButton());props.outlineTarget?.(outline);
  const toolbarButtons=()=><>
      {profile()==="full"&&<>{choices("reeflat-heading-1",text("markdown.paragraphStyle"),paragraph,!editable())}{divider()}</>}
      {button("reeflat-bold",text("markdown.bold"),()=>apply(toggleFormat(source(),selection(),"bold")),!editable()||literal())}
      {button("reeflat-italic",text("markdown.italic"),()=>apply(toggleFormat(source(),selection(),"italic")),!editable())}
      {profile()==="full"&&<>
        {button("reeflat-strikethrough",text("markdown.strikethrough"),()=>apply(toggleFormat(source(),selection(),"strike")),!editable()||literal())}
        {button("reeflat-code",text("markdown.inlineCode"),()=>apply(toggleFormat(source(),selection(),"code")),!editable()||literal())}
        {divider()}
      </>}
      {profile()==="full"&&choices("reeflat-list",text("markdown.lists"),lists,!editable()||literal())}
      {profile()==="full"&&button("reeflat-quote",text("markdown.quote"),()=>apply(quoteFormat(source(),selection())),!editable()||literal())}
      {button("reeflat-link",text("markdown.link"),()=>apply(link(source(),selection(),"",false,text("markdown.linkText"))),!editable())}
      {profile()==="full"&&choices("reeflat-add",text("markdown.insert"),insert,!editable(),false)}
      {props.embedded&&props.tools&&<>{divider()}{props.tools()}</>}
      {profile()==="full"&&cell()&&button("reeflat-table",text("markdown.tableActions"),tableMenu,!editable())}
      {profile()==="full"&&cell()&&button("reeflat-rename",text("markdown.editCell"),origin=>void tableCellEditor(origin),!editable())}
    </>;
  const keys=["mod+b","mod+i","mod+k","mod+shift+x","mod+s",...props.onFind?["mod+f"]:[],...Array.from({length:7},(_,index)=>"mod+alt+"+index)];
  return <View class={sizing()} captureKeys={!composition()&&profile()==="full"?keys:[]} onKeyDown={event=>{
    const {control,platform,shift,alt,altGraph}=event.modifiers,key=event.key.toLowerCase();
    if(event.isComposing||composition()||event.repeat||altGraph||!(control||platform))return;
    if(profile()!=="full")return;
    if(key==="f"&&!alt&&!shift){props.onFind?.();return;}
    if(key==="s"&&!alt&&!shift){props.onSave?.();return;}
    if(!editable())return;
    if(alt&&!shift&&/^[0-6]$/.test(key))apply(key==="0"&&literal()?fence(source(),selection()):headingLevel(source(),selection(),Number(key)));
    else if(!alt&&!shift&&key==="k")apply(link(source(),selection(),"",false,text("markdown.linkText")));
    else if(!alt&&(!shift&&(key==="b"||key==="i")||shift&&key==="x"))apply(toggleFormat(source(),selection(),key==="b"?"bold":key==="i"?"italic":"strike"));
   }} {...dropTarget.events}
   style={{backgroundColor:tokens()["editor-bg"],borderWidth:props.embedded?0:1,borderColor:tokens().border,borderRadius:props.embedded?0:8,overflow:"hidden"}}>
    {review()&&resolveConflict(review()!)}
    <View class={sizing()} style={{flexDirection:"column",display:review()?"none":"flex"}}>
    {toolbar()&&!props.embedded&&<View class="flex-row items-center justify-end" style={{gap:4,paddingHorizontal:12,height:40}}>
      {props.headerControls?.()}{props.status?.()}{props.tools?.()}
      {profile()==="full"&&!props.outlineTarget&&button("reeflat-outline",text("markdown.documentOutline"),()=>headings.set(!headings()))}
      {undoButtons()}
      {props.options?.mode===undefined&&!props.modeTarget&&modeButton()}
    </View>}
    {toolbar()&&props.embedded&&profile()==="compact"&&mode()!=="preview"&&<View class="flex-row items-center" style={{gap:2,marginTop:4}}>{toolbarButtons()}</View>}
    {headings()&&outline()}
    <View class={mode()==="split"?"flex-1 flex-row":sizing()} ref={node=>trigger=node} onLayout={event=>{
      const size=event.bounds.size;
      if(size.width>0&&size.height>0){
        if(width&&width!==size.width)keepPosition();
        width=size.width;
      }
    }} style={{padding:profile()==="compact"&&!props.embedded?12:0,marginHorizontal:mode()==="split"?Math.max(6,(props.readingInset??0)*2-28):props.readingInset??0,overflow:"hidden"}}>
      <View class={sizing()} testID="markdown-body" style={{flexDirection:"column",display:mode()==="preview"?"none":"flex",paddingTop:profile()==="input"?0:12,paddingLeft:profile()==="full"?14:0}}
        {...contact("source")}>{untracked(sourceField)}</View>
      {mode()==="preview"?previewList(false):mode()==="split"&&previewList(true)}
    </View>
    {toolbar()&&(!props.embedded||profile()!=="compact"&&mode()!=="preview")&&(props.touch?
      <Scroll smoothWheel horizontal style={{height:45,flexShrink:0,borderTopWidth:1,borderColor:tokens()["border-soft"]}}><View class="flex-row items-center">{toolbarButtons()}</View></Scroll>:
      <View class="flex-row flex-wrap items-center justify-center" style={{gap:2,minHeight:41,borderTopWidth:1,borderColor:tokens()["border-soft"]}}>{toolbarButtons()}</View>)}
    {props.count?props.count(count()):showCount()&&<Text style={{textAlign:"right",height:22,paddingRight:12,fontSize:12,color:tokens()["text-muted"]}}>{count()} {text("markdown.characters")}</Text>}
    </View>
    {dropTarget.overlay()}
  </View>;
}
