import { fontScale, keymap, platform, List, computed, untracked, Image, View, Text, Scroll, signal, effect, cleanup, type ViewRef, type ListRef } from "nsh";
import {RichEditor,createRichEditor,baseKeymap,setTextSelection,type RichEditorRef,type TextViewImage} from "nsh/base";
import {Input,Switch} from "../FormControls";
import type { JSX } from "nsh/jsx-runtime";
import {appearanceTokens as tokens,semanticIcons} from "../native-appearance";
import { icons } from "../icons";
import { translate,type Language } from "../language";
import { markdownDocument,markdownIndex,sharedDraft } from "../adapters";
import type {MarkdownEditorOptions,MarkdownEditorProfile,EditorMode} from "../editor-options";
import {layers,presentLayer} from "../LayerHost";
import {Preview,previewCache,bodyType} from "./preview";
import {TextMergeReview} from "./MergeReview";
import {BlockDirectory,floorIndex,type BlockSpan} from "./structure";
import {RowHeights,mapReadingAnchor,type ReadingAnchor} from "./scroll";
import {documentHistory,difference,codePoints} from "./revisions";
import {replaceSource,type Change,type Selection} from "./source";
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
  fontSize?:number;lineHeight?:number;countEnabled?:boolean;onFind?:()=>void;onNavigate?:(absolute:number)=>void;
  source:string; onChange:(next:string)=>void; label:string;
  onAdopt?:(value:string)=>void;onDiverge?:(local:string,displayed:string,pending:string)=>void;
  onFocusChange?:(focused:boolean)=>void;
  readOnly?:boolean;profile?:MarkdownEditorProfile;options?:MarkdownEditorOptions;locale?:Language;
  onCompositionChange?:(active:boolean)=>void;onLink?:(target:string,wiki?:boolean)=>void;
  image?:(image:TextViewImage)=>JSX.Element;
  completions?:(query:string)=>Promise<readonly {target:string;label:string}[]>;
}
export function Editor(props:SharedEditorProps){
 function mountDocument(_token?:string|number){return untracked(()=><EditorDocument {...props}/>);}
 return <>{mountDocument(props.resetToken)}</>;
}
function EditorDocument(props:SharedEditorProps) {
  const text=(key:string)=>translate(props.locale??"en",key);
  const profile=()=>props.profile??"full", toolbar=()=>props.options?.toolbar??profile()!=="input";
  const requested=signal<EditorMode>(profile()==="input"?"source":"live");
  const source=signal(props.source), composition=signal(false), selection=signal<Selection>({anchor:0,head:0});
  const headings=signal(false),draft=sharedDraft(props.source);
  const review=signal<{base:string;local:string;latest:string}|undefined>(undefined);
  const desired=():EditorMode=>props.options?.mode??(profile()==="input"?"source":profile()!=="full"&&requested()==="split"?"live":requested());
  const mode=computed<EditorMode>(previous=>composition()&&previous?previous:desired());
  const editable=()=>!props.readOnly&&!composition()&&!review()&&mode()!=="preview";
  const prepared=props.stream?.catalog;
  const history=documentHistory(),epoch=signal(0),directory=signal(prepared?.source===source()?prepared:new BlockDirectory(source()));
  const showCount=computed(()=>props.countEnabled!==false&&props.count!==false&&(!!props.count||profile()==="full"));
  const count=signal(0);
  effect(()=>count.set(showCount()?untracked(()=>props.stream?.catalog?.source===source()?props.stream.points??codePoints(source()):codePoints(source())):0));
  const editing=signal<{from:number;tail:number;slot:BlockSpan}|undefined>(undefined);
  let windowInfo=props.stream,readingOnly=props.readOnly,parked:Selection|undefined;
  const origin=()=>windowInfo?.start??0;
  const transition=signal<BlockDirectory|undefined>();
  const windowed=computed<boolean>(previous=>previous||source().length>65536);
  const segmented=computed(()=>mode()==="live"||mode()!=="preview"&&windowed());
  const rows=computed(()=>{
    const shared=transition();
    if(shared)return shared.range(0,shared.length);
    const catalog=directory(),span=editing();
    return span?catalog.live(span.from,catalog.source.length-span.tail,span.slot):catalog.range(0,catalog.length);
  });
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
        cache(row.source,row.kind==="codeBlock"&&row.continued,references(row.source));
      }
      if(first<=last&&first<catalog.length)prefetchFrame=requestAnimationFrame(slice);
    }
    prefetchFrame=requestAnimationFrame(slice);
  }
  const scrollHeights=new RowHeights();
  const sliceHeight=()=>signal<{layout:string;token:unknown;height:number}>();
  const measuredSlices={body:sliceHeight(),preview:sliceHeight()};
  const heldTrack=signal<"body"|"preview"|undefined>();
  function rowEstimate(pane:"body"|"preview"){
    const sample=measuredSlices[pane](),catalog=directory(),length=catalog.length;
    const fallback=pane==="body"?48:52;
    if(!sample||sample.layout!==metric(pane)||sample.token!==props.resetToken||length<3)return fallback;
    for(const index of [1,Math.floor(length/2),length-2]){
      const row=catalog.at(index);
      if(!row.continued||row.kind!=="paragraph"||row.source.length<3072)return fallback;
    }
    return sample.height;
  }
  function measureRow(row:BlockSpan,pane:"body"|"preview",height:number){
    const layout=metric(pane);
    if(heldTrack()===pane)return;
    scrollHeights.set(row,layout,height);
    if(!row.continued||row.kind!=="paragraph"||row.source.length<3072||row.source.length>4096||!(height>0)||!Number.isFinite(height)||busy())return;
    const estimate=measuredSlices[pane],sample=untracked(estimate),token=props.resetToken;
    if(sample?.layout!==layout||sample.token!==token)estimate.set({layout,token,height});
  }
  const extent=signal(38),available=signal(360);
  let mount=0,sizeFrame=0,width=0;
  let focusEditor:RichEditorRef|undefined,trigger:ViewRef|undefined,splitScroll:ListRef|undefined;
  let liveScroll:ListRef|undefined,anchor:ReadingAnchor|undefined;
  let sourceScroll=0,scrollOwner:"source"|"preview"|undefined,scrollFrame=0,scrollTicket=0;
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
  let pointer=false,inertia=false,wheelUntil=0,gesture=0,readingFrame=0,restoreFrame=0;
  let scroll=0,viewport=0,height=0,reason="",direction=0,loadedEdge="";
  const busy=()=>!alive||props.visible===false||composition()||pointer||inertia||Date.now()<wheelUntil;
  function user(pane:"source"|"preview"){
    claim(pane);gesture++;reason="";cancelAnimationFrame(restoreFrame);
  }
  function contact(pane:"source"|"preview"){
    return {
      onTouchStartCapture:()=>{pointer=true;user(pane);},
      onTouchEndCapture:()=>{pointer=false;},
      onTouchCancelCapture:()=>{pointer=false;inertia=false;heldTrack.set(undefined);},
      onWheel:()=>{wheelUntil=Date.now()+200;user(pane);},
      onScrollDragStart:()=>{
        pointer=true;user(pane);
        const side=pane==="preview"?"preview":"body";
        if(platform.os==="windows"&&rowEstimate(side)>52)heldTrack.set(side);
      },
      onScrollDragEnd:()=>{pointer=false;heldTrack.set(undefined);},
      onMomentumStart:()=>{inertia=true;user(pane);},
      onMomentumEnd:()=>{inertia=false;},
      onScrollEnd:()=>{wheelUntil=0;inertia=false;pointer=false;heldTrack.set(undefined);edgeAtRest();}
    };
  }
  function reader(){
    return mode()==="preview"||mode()==="split"&&scrollOwner==="preview"?splitScroll:segmented()?liveScroll:undefined;
  }
  async function reading(){
    const list=reader(),catalog=directory(),visible=list===liveScroll&&list?rows():catalog;
    const position=await list?.measureScrollPosition();
    if(!position||!alive||transition()||list!==reader()||catalog!==directory()||position.index>=visible.length)return;
    const row=visible.at(position.index),size=scrollHeights.get(row,metric(list===liveScroll?"body":"preview"));
    const inside=size?Math.floor(Math.min(1,Math.max(0,position.offset/size))*(row.to-row.from)):0;
    anchor={version:catalog.version,id:row.id,offset:row.from,inside,y:-position.offset};
    return readingState(anchor,scroll,height,viewport,reason);
  }
  function keepPosition(afterSplice=false){
    const saved=anchor,ticket=gesture;
    if(!saved||busy())return;
    cancelAnimationFrame(restoreFrame);
    const restore=async()=>{
      const list=reader(),visible=list===liveScroll&&list?rows():directory();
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
    readingFrame=requestAnimationFrame(()=>{if(alive&&props.visible!==false){void reading();edgeAtRest();}});
    synchronize(pane,pane==="preview"?movedPreview:()=>movedSource(sourceScroll));
  }
  function edgeAtRest(){
    if(!direction||busy()||!props.onWindowEdge||!windowInfo||reason)return;
    if(direction<0&&scroll<viewport)void loadEdge("before");
    else if(direction>0&&height-scroll<=2*viewport)void loadEdge("after");
    else loadedEdge="";
  }
  async function loadEdge(edge:"before"|"after"){
    const window=windowInfo,ticket=revision;
    if(!window?.[edge]||!props.onWindowEdge||busy()||reason||direction!==(edge==="after"?1:-1))return;
    const request=window.start+":"+edge;
    if(loadedEdge===request)return;
    loadedEdge=request;
    const position=await reading();
    if(!position||ticket!==revision||window!==windowInfo||busy()){loadedEdge="";return;}
    props.onWindowEdge(edge,position.offset+position.inside);
  }
  cleanup(()=>{cancelAnimationFrame(readingFrame);cancelAnimationFrame(restoreFrame);});
  let lastMetric="";
  effect(()=>{
    const layout=metric("body");
    if(lastMetric&&layout!==lastMetric)untracked(keepPosition);
    lastMetric=layout;
  });
  function activate(offset:number){
    const block=directory().block(offset);
    const span=block&&block.to>=offset?block:{from:offset,to:offset,id:0,source:"",kind:"paragraph"};
    const previous=editing(),tail=source().length-span.to;
    if(previous?.from===span.from&&previous.tail===tail&&previous.slot.id===span.id)return;
    const known=scrollHeights.get(span,metric("active"))??scrollHeights.get(span,metric("body"));
    extent.set(known??Math.max(38,Math.ceil(typography().lineHeight)+10));
    editing.set({from:span.from,tail,slot:span});
  }
  if(!props.embedded||!source().trim()||mode()!=="live"&&segmented())activate(directory().block(0)?.from??0);
  function visibleSource(){
    const range=editing();
    if(mode()==="preview"||segmented()&&!range)return {text:"",from:0};
    if(!segmented()||!range)return {text:source(),from:0};
    return {text:source().slice(range.from,source().length-range.tail),from:range.from};
  }
  const initial=visibleSource();
  let base=initial.from,index=markdownIndex(initial.text),synchronizing=false;
  const session=(text:string)=>createRichEditor({doc:markdownDocument(text),plugins:[baseKeymap()]});
  let content=session(initial.text);
  function place(){
    const {anchor,head}=selection();
    content.run(setTextSelection(index.position(anchor-base),index.position(head-base)));
  }
  function present(){
    if(content.composing||composition())return;
    const visible=visibleSource();
    if(visible.from===base&&visible.text===index.text)return;
    const previous=content;
    focusEditor=undefined;base=visible.from;index=markdownIndex(visible.text);
    content=session(index.text);place();
    epoch.set(epoch()+1);
    void Promise.resolve().then(()=>previous.dispose());
  }
  function recoverFocus(){
    if(!focused||parked||mode()==="preview")return;
    const ticket=gesture,owner=content;
    requestAnimationFrame(()=>{
      if(!alive||!focused||parked||busy()||ticket!==gesture||owner!==content)return;
      focusEditor?.focus();
    });
  }
  let lastMode=mode();
  effect(()=>{
    const next=mode();
    if(next===lastMode)return;
    lastMode=next;scrollOwner=undefined;scrollTicket++;
    untracked(()=>{
      if(segmented())activate(selection().head);
      present();
      keepPosition();
    });
  });
  function replace(next:string,record:boolean,shift=0){
    const before=source();
    if(before===next&&!shift)return;
    if(shift){
      const slide=directory().slide(next,shift);
      if(slide&&slide.shared!==directory()&&slide.shared!==slide.next){
        transition.set(slide.shared);
        void Promise.resolve().then(()=>{if(alive&&transition()===slide.shared)transition.set(undefined);});
      }
      revision++;scrollTicket++;
      if(showCount())count.set(codePoints(next));
      directory.set(slide?.next??new BlockDirectory(next));source.set(next);
      return;
    }
    const edit=!record&&next.startsWith(before)?{from:before.length,removed:"",inserted:next.slice(before.length)}:
      difference(before,next,record?Math.min(selection().anchor,selection().head):Math.min(before.length,next.length));
    if(record)history.record(edit,origin());
    if(showCount()){
      const points=!record&&windowInfo?.catalog?.source===next?windowInfo.points:undefined;
      count.set(points??count()+codePoints(edit.inserted)-codePoints(edit.removed));
    }
    revision++;scrollTicket++;
    const catalog=new BlockDirectory(next,directory(),edit,!record?windowInfo?.catalog:undefined);
    const above=anchor&&edit.from<anchor.offset;
    if(anchor)anchor=mapReadingAnchor(anchor,catalog.version,edit.from,edit.removed.length,edit.inserted.length);
    directory.set(catalog);source.set(next);
    if(above)keepPosition(true);
  }
  function acceptSource(next:string|undefined){
    if(next===undefined)return;
    history.reset();parked=undefined;
    const {anchor,head}=selection();
    selection.set({anchor:Math.min(anchor,next.length),head:Math.min(head,next.length)});
    replace(next,false);
    if(props.embedded&&mode()==="live"&&next.trim())editing.set(undefined);else activate(selection().head);
    present();props.onAdopt?.(next);
  }
  let transfer=0;
  effect(()=>{
    const ticket=++transfer;
    if(props.visible===false)return;
    const incoming=props.source,window=props.stream,readOnly=props.readOnly;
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
        replace(incoming,false,shift);
        selection.set(next);
        if(parked)editing.set(undefined);
        else if(editing()||focused||mode()!=="live"&&segmented())activate(next.head);
        present();
        if(shift)recoverFocus();
        if(shift&&priorAnchor){
          anchor={...priorAnchor,version:directory().version,offset:where(priorAnchor.offset)};
          keepPosition(true);
        }
        return;
      }
      acceptSource(draft.receive(incoming));
    };
    if(window&&windowInfo&&window.id===windowInfo.id)void Promise.resolve().then(receive);
    else untracked(receive);
  });
  cleanup(()=>{
    alive=false;cancelAnimationFrame(prefetchFrame);releaseKeys?.();cancelAnimationFrame(scrollFrame);
    props.modeTarget?.(()=>null);props.outlineTarget?.(()=>null);
    void Promise.resolve().then(()=>content.dispose());
  });
  function syncSelection(){
    if(synchronizing||!alive||content.composing)return;
    const range=content.selection;
    const anchor=base+index.offset(range.anchor??1),head=base+index.offset(range.head??1);
    if(selection().anchor!==anchor||selection().head!==head){parked=undefined;selection.set({anchor,head});}
  }
  function publish(next:string,record=true){
    replace(next,record);
    const matched=draft.snapshot().pending===next;
    const conflict=draft.input(next,history.canRedo());
    if(matched)props.onAdopt?.(next);
    if(!conflict){props.onChange(next);return;}
    if(props.onDiverge)props.onDiverge(next,conflict.displayed,conflict.pending);
    else review.set({base:conflict.displayed,local:next,latest:conflict.pending});
  }
  function resolveConflict(held:NonNullable<ReturnType<typeof review>>){
    return <Scroll class="flex-1"><TextMergeReview base={held.base} local={held.local} remote={held.latest} locale={props.locale??"en"} canApply={!props.readOnly}
     onApply={async value=>{
       if(review()!==held||props.source!==held.latest||props.readOnly)throw Error("changed");
       draft.resolve(held.latest);props.onAdopt?.(held.latest);review.set(undefined);publish(value);activate(0);present();
     }}/></Scroll>;
  }
  function capture(){
    if(synchronizing||props.readOnly||composition()||content.composing||review())return;
    const value=content.getText();
    if(value===index.text){syncSelection();return;}
    const wasSegmented=segmented();
    const next=source().slice(0,base)+value+source().slice(base+index.text.length);
    index=markdownIndex(value);
    publish(next);syncSelection();
    if(!wasSegmented&&segmented()){
      activate(selection().head);
      present();
      liveScroll?.scrollToIndex({index:Math.max(0,rows().index(selection().head)),animated:false});
      recoverFocus();
    }
    if(!trigger||composition()||content.composing)return;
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
    if(!change||!editable()||content.composing)return;
    publish(change.source,record);
    selection.set(change.selection);
    if(segmented())activate(change.selection.head);
    const visible=visibleSource();
    synchronizing=true;
    try{
      if(base!==visible.from)present();
      else if(index.text!==visible.text){
        index=markdownIndex(visible.text);content.setContent(markdownDocument(visible.text));
      }
      place();
    }finally{synchronizing=false;}
    if(!holdFocus){
      if(focusEditor)focusEditor.focus();
      else if(segmented()){
        liveScroll?.scrollToIndex({index:Math.max(0,rows().index(selection().head)),animated:false});
        recoverFocus();
      }
    }
  }
  function replay(forward:boolean){
    if(editable()&&!content.composing)apply(history.move(source(),forward,origin()),false,false);
  }
  async function menu(actions:Action[],origin?:ViewRef){
    if(composition()||!origin)return;
    const measured=await origin.measure();if(!measured)return;
    const key="markdown-menu-"+(++nextMenuNumber);
    presentLayer({key,kind:"menu",placement:"anchor",anchor:{...measured.pagePosition,...measured.bounds.size},returnFocus:()=>origin.focus(),content:()=><View role="menu" style={{width:196,minWidth:180,backgroundColor:tokens()["menu-bg"],borderColor:tokens()["menu-border"],borderWidth:parseFloat(tokens()["border-width"]),borderRadius:parseFloat(tokens()["menu-radius"]),padding:6}}>
      {actions.map(action=><View role="menuitem" class="flex-row items-center" style={{height:36,flexShrink:0,paddingHorizontal:12,gap:8,borderRadius:6,opacity:action.disabled?.45:1}} hoverStyle={{backgroundColor:tokens()["menu-hover-bg"]}} focusVisibleStyle={{outlineWidth:1,outlineColor:tokens().accent}} focusable disabled={action.disabled} onPress={async()=>{if(await layers.dismiss("programmatic"))action.run();}}>
        {action.icon&&<Image src={semanticIcons()[action.icon]} style={{width:16,height:16,tintColor:tokens()["button-text"]}}/>}<Text style={{flex:1,numberOfLines:1,fontSize:14,color:tokens().text}}>{action.label}</Text>{action.checked&&<Image src={semanticIcons()["reeflat-check"]} style={{width:14,height:14,tintColor:tokens().text}}/>}</View>)}</View>});
  }
  function button(icon:keyof typeof icons,label:string,action:(origin:ViewRef)=>void,disabled=false,dropdown=false){
    let origin:ViewRef;
    return <View ref={node=>origin=node} class="flex-row items-center justify-center" style={{height:props.touch?44:32,gap:2,width:props.touch?44:dropdown?(icon==="reeflat-list"?42:46):32,borderRadius:6,opacity:disabled?.45:1}} hoverStyle={{backgroundColor:tokens()["row-hover-bg"]}} focusVisibleStyle={{outlineWidth:1,outlineColor:tokens().accent}} role="button" focusable accessibilityLabel={label} disabled={disabled} onPress={()=>action(origin)}>
      <Image src={semanticIcons()[icon]} style={{width:16,height:16,tintColor:tokens()["button-text"]}}/>{dropdown&&<Image src={semanticIcons()["reeflat-chevron-down"]} style={{width:icon==="reeflat-list"?10:12,height:12,tintColor:tokens()["text-secondary"]}}/>}</View>;
  }
  const divider=()=><View style={{width:1,height:20,marginHorizontal:2,backgroundColor:tokens()["border-soft"]}}/>;
  async function movedSource(offset:number){
    if(!splitScroll||!directory().length)return;
    if(segmented()){
      const current=rows(),ticket=scrollTicket,position=await liveScroll?.measureScrollPosition();
      if(!alive||ticket!==scrollTicket||rows()!==current||!position||position.index>=current.length)return;
      const item=current.at(position.index),row=Math.max(0,directory().index(item.from));
      splitScroll.scrollToIndex({index:row,viewOffset:-position.offset,animated:false});
      return;
    }
    const position=content.posAtCoords({x:0,y:offset});
    if(position===null&&offset>0)return;
    const at=position===null?0:index.offset(position);
    const row=Math.max(0,directory().index(at)),block=directory().at(row);
    const progress=Math.max(0,Math.min(1,(at-block.from)/Math.max(1,block.to-block.from)));
    splitScroll.scrollToIndex({index:row,viewOffset:-progress*(scrollHeights.get(block,metric("preview"))??52),animated:false});
  }
  async function movedPreview(ticket:number){
    const position=await splitScroll?.measureScrollPosition();
    if(!alive||ticket!==scrollTicket||!position||composition()||position.index>=directory().length)return;
    const block=directory().at(position.index);
    if(segmented()){
      liveScroll?.scrollToIndex({index:Math.max(0,rows().index(block.from)),viewOffset:-position.offset,animated:false});
      return;
    }
    if(!focusEditor)return;
    const sourceTop=(at:number)=>(content.coordsAtPos(index.position(at)) as {y:number}|null)?.y;
    const top=sourceTop(block.from),bottom=sourceTop(Math.min(source().length,block.to+2));
    const progress=Math.max(0,Math.min(1,position.offset/(scrollHeights.get(block,metric("preview"))??52)));
    if(top===undefined||bottom===undefined||!Number.isFinite(top+bottom)){
      let target=block.from+Math.floor(progress*(block.to-block.from));
      if(/[\uDC00-\uDFFF]/.test(source()[target]))target--;
      focusEditor.scrollToPosition(index.position(target),{block:"start",animated:false});return;
    }
    focusEditor.setScrollOffset({x:0,y:Math.max(0,top+progress*(bottom-top))});
  }
  cleanup(()=>{mount++;cancelAnimationFrame(sizeFrame);});
  function sourceField(){
    epoch();
    const ticket=++mount,owner=content;
    const mounted=()=>alive&&owner===content&&ticket===mount;
    function measure(height:number){
      if(ticket!==mount||!segmented()||!Number.isFinite(height)||height<=0)return;
      const layout=metric("active"),at=base;
      cancelAnimationFrame(sizeFrame);
      sizeFrame=requestAnimationFrame(()=>{
        if(ticket!==mount||layout!==metric("active")||at!==base||!segmented())return;
        const next=Math.max(38,Math.ceil(height)+10);
        const row=directory().block(at);
        if(row&&row.source===index.text)scrollHeights.set(row,layout,next);
        if(next!==extent())extent.set(next);
      });
    }
    return <RichEditor class="flex-1" testID="markdown-input" onContentSizeChange={event=>measure(event.contentSize.height)} ref={node=>focusEditor=node} editor={content} editable={!props.readOnly} accessibilityLabel={props.label} placeholder={props.options?.placeholder}
      styles={{root:{color:tokens()["editor-text"],backgroundColor:tokens()["editor-bg"],...typography()}}}
      onPasteFiles={event=>{
       if(!props.onFiles||!editable())return;
       const {files,uris,tooLarge}=event.paste;
       props.onFiles(files.map(item=>new File([new Uint8Array(item.data)],item.name,{type:item.mime})),!files.length&&!!uris.length,!!tooLarge.length);
      }}
      onChange={()=>{if(mounted())capture();}} onSelectionChange={()=>{if(mounted())syncSelection();}} onScroll={event=>{if(mounted()){sourceScroll=event.offset.y;synchronize("source",()=>movedSource(sourceScroll));}}} onFocus={()=>{if(!mounted())return;focused=true;claim("source");
       releaseKeys?.();
       releaseKeys=keymap.bind({"mod+z":()=>replay(false),"mod+shift+z":()=>replay(true),"mod+y":()=>replay(true)},{when:"always",forFocus:true,repeat:false});
       draft.focus(true);props.onFocusChange?.(true);}}
      onBlur={()=>{if(!mounted())return;focused=false;releaseKeys?.();acceptSource(draft.focus(false));props.onFocusChange?.(false);}}
      onCompositionChange={event=>{if(!mounted())return;composition.set(event.composing);if(!event.composing)capture();acceptSource(draft.composition(event.composing));props.onCompositionChange?.(event.composing);}}/>;
  }
  function preview(row:BlockSpan){
    const {from,source:value}=row;
    function valid(){
      const live=directory().block(from);
      return alive&&props.visible!==false&&live?.id===row.id&&source().slice(from,row.to)===value;
    }
    return <Preview cache={cache} source={value} fontSize={props.fontSize} lineHeight={props.lineHeight} code={row.kind==="codeBlock"&&row.continued} definitions={references(value)} onHoverLink={props.onHoverLink} onTask={(offset,checked)=>{
      if(props.readOnly||composition()||!valid()||offset>=value.length)return;
      const change=replaceSource(source(),from+offset,from+offset+1,checked?"x":" ");
      if(mode()==="preview")publish(change.source);else apply(change,true);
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
  const insert=():Action[]=>{
   const column=text("markdown.column1"), title=text("markdown.column2"), phrase=text("markdown.text2");
   return [
    {label:text("markdown.codeBlock"),icon:"reeflat-square-code",run:()=>apply(fence(source(),selection()))},
    {label:text("markdown.table"),icon:"reeflat-table",disabled:literal(),run:()=>apply(insertBlock(source(),selection(),"| "+column+" | "+title+" |\n| --- | --- |\n| "+phrase+" | "+phrase+" |",2,column.length))},
    {label:text("markdown.horizontalRule"),icon:"reeflat-minus",disabled:literal(),run:()=>apply(insertBlock(source(),selection(),"---"))},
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
    presentLayer({key,kind:"popover",placement:"anchor",anchor:{...area.pagePosition,...area.bounds.size},
     beforeClose:()=>!cellComposing,returnFocus:()=>focusEditor?.focus(),content:()=><Input
       accessibilityLabel={text("markdown.cellMarkdown")} value={buffer()}
       readonly={!editable()&&!cellComposing}
       onCompositionChange={event=>{cellComposing=event.composing;layers.composition(cellComposing);if(!cellComposing)update(buffer());}}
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
   presentLayer({key:"markdown-image-size-"+(++nextMenuNumber),kind:"popover",placement:"anchor",
     anchor:{...area.pagePosition,...area.bounds.size},returnFocus:()=>origin.focus(),content:()=><View role="group" style={{width:264,padding:16,gap:12,borderRadius:10,borderWidth:1,borderColor:tokens().border,backgroundColor:tokens().surface}} accessibilityLabel={text("markdown.imageSize")}>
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
    const valid=()=>alive&&focused&&props.visible!==false&&ticket===revision&&selection()===cursor&&editable()&&!content.composing;
    const found=await props.completions(query.query).catch(()=>[]);
    if(!valid()||!found.length)return;
    await menu(found.map(item=>({label:item.label,run:()=>{if(alive&&props.visible!==false&&ticket===revision&&selection()===cursor&&editable()&&!content.composing)apply(chooseWiki(snapshot,cursor.head,item.target));}})),origin);
  }
  const folded=signal(new Set<number>()),dragging=signal(false);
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
    if(!alive||composition()||content.composing||from<0||from>source().length)return;
    parked=undefined;
    selection.set({anchor:from,head:from});
    if(segmented())activate(from);
    present();place();props.onOutlineNavigate?.();
    const target=content,ticket=gesture;
    cancelAnimationFrame(restoreFrame);
    requestAnimationFrame(()=>{
      if(!alive||target!==content||composition()||props.visible===false||ticket!==gesture)return;
      reason="navigate";
      if(mode()==="preview"){
        if(directory().length)splitScroll?.scrollToIndex({index:Math.max(0,directory().index(from)),animated:false});
        return;
      }
      function focus(){
        if(!alive||target!==content||composition()||ticket!==gesture||props.visible===false)return;
        if(mode()==="split")claim("source");
        focusEditor?.scrollToPosition(index.position(from-base),{block:"start",animated:false});
        focusEditor?.focus();
      }
      if(segmented()){
        const row=Math.max(0,rows().index(from));
        if(!focusEditor||rows().length&&rows().at(row).continued){
          liveScroll?.scrollToIndex({index:row,viewOffset:row===0?bodyTop:0,animated:false});
          requestAnimationFrame(focus);return;
        }
        focusEditor.node.reveal({vertical:"nearest",animated:false});
      }
      focus();
    });
  }
  props.bind?.({mode,navigate,viewport:reading,position:()=>[source(),selection().anchor,selection().head,composition()],insert(text){
    if(!editable()||content.composing)return false;
    const {anchor,head}=selection();
    apply(replaceSource(source(),Math.min(anchor,head),Math.max(anchor,head),text));return true;
  },foldOutline:fold=>folded.set(new Set(fold?all().map(heading=>heading.id):[]))});
  function toggleHeading(id:number){
    const next=new Set(folded());if(!next.delete(id))next.add(id);folded.set(next);
  }
  function outline(){
    const target=()=>props.touch?44:32;
    return <List viewport={props.outlineTarget?"parent":"own"} style={{maxHeight:props.outlineTarget?undefined:240}} estimatedItemSize={target()} each={visibleHeadings()} keyExtractor={heading=>String(heading.id)}>{heading=>
     <View class="flex-row items-center" style={{paddingLeft:(heading().level-1)*12,minHeight:target(),borderRadius:6,backgroundColor:current()===heading().id?tokens()["accent-soft"]:"transparent"}}>
      {heading().children?button(folded().has(heading().id)?"reeflat-chevron-right":"reeflat-chevron-down",heading().text,()=>toggleHeading(heading().id)):<View style={{width:target()}}/>}
      <View class="flex-1 justify-center" style={{minHeight:target()}} role="button" focusable onPress={()=>props.stream?.headings&&props.onNavigate?props.onNavigate(heading().from):navigate(heading().from)}><Text style={{color:current()===heading().id?tokens().accent:tokens().text,numberOfLines:1,textOverflow:"ellipsis"}}>{heading().text}</Text></View>
     </View>}</List>;
  }
  const modeButton=()=>button(modeIcons[mode()],text(modeNames[mode()]),origin=>void menu(modes().map(value=>({label:text(modeNames[value]),checked:value===mode(),icon:modeIcons[value],disabled:composition(),run:()=>requested.set(value)})),origin),composition());
  const undoButtons=()=><>
   {button("reeflat-undo",text("markdown.undo"),()=>replay(false),!editable()||!history.canUndo())}
   {button("reeflat-redo",text("markdown.redo"),()=>replay(true),!editable()||!history.canRedo())}
  </>;
  const keyOf=(row:BlockSpan)=>String(row.id);
  const edges={
    onLoadMoreAtStart:()=>void loadEdge("before"),loadMoreAtStartThreshold:1,
    onLoadMore:()=>void loadEdge("after"),loadMoreThreshold:1
  };
  const bodyTop=16;
  function cellBody(item:()=>BlockSpan,rowIndex:()=>number){
    const active=computed(()=>editing()?.slot===item());
    return <>{active()?<View style={{height:Math.min(Math.max(38,available()-(rowIndex()===0?bodyTop:0)),extent()),flexShrink:0}}>{sourceField()}</View>:
      measuredCell(item,"body")}</>;
  }
  function measuredCell(item:()=>BlockSpan,pane:"body"|"preview"){
    let view:ViewRef;
    const identity=computed(()=>item().id);
    effect(()=>{
      const id=identity(),key=metric(pane);
      if(props.visible===false||!view||scrollHeights.get(untracked(item),key)!==undefined)return;
      let bound=true;
      cleanup(()=>bound=false);
      void view.measure().then(frame=>{
        if(bound&&alive&&frame&&id===identity()&&key===metric(pane))measureRow(item(),pane,frame.bounds.size.height);
      });
    });
    return <View ref={node=>view=node} role={pane==="body"?"button":undefined}
      style={{height:heldTrack()===pane&&item().continued?scrollHeights.get(item(),metric(pane))??rowEstimate(pane):undefined,
        paddingBottom:pane==="preview"?12:item().kind==="heading"?24:item().kind==="paragraph"?20:0}}
      onLayout={event=>measureRow(item(),pane,event.bounds.size.height)}
      onPress={pane==="body"?()=>{if(!props.readOnly)navigate(item().from);}:undefined}>
      {pane==="preview"||mode()==="live"?preview(item()):<Text style={{...typography(),color:tokens()["editor-text"]}}>{item().source}</Text>}
    </View>;
  }
  const liveBlocks=()=><List class="flex-1" testID="markdown-body" ref={node=>liveScroll=node} each={rows()} keyExtractor={keyOf}
   {...contact("source")} {...edges} onScroll={event=>scrolled("source",event)}
   onLayout={event=>{if(event.bounds.size.height>0)available.set(event.bounds.size.height);}}
   onContentSizeChange={event=>{if(reader()===liveScroll)height=event.size.height;}}
   onPrefetch={({first,last})=>{if(mode()==="live")prefetch(rows(),first,last);}}
   estimatedItemSize={rowEstimate("body")} contentStyle={{paddingTop:bodyTop}} footer={()=><View style={{height:80}} onPress={()=>navigate(source().length)}/>}>
    {cellBody}
  </List>;
  function previewList(split:boolean){
    return <View class="flex-1" style={split?{paddingTop:12,paddingHorizontal:18,borderLeftWidth:1,borderColor:tokens()["border-soft"]}:{}}>
      <List class="flex-1" testID="markdown-preview" ref={node=>splitScroll=node} accessibilityLabel={text("markdown.markdownPreview")} each={transition()??directory()} onPrefetch={({first,last})=>prefetch(directory(),first,last)} keyExtractor={keyOf} estimatedItemSize={rowEstimate("preview")}
       {...contact("preview")} {...edges} onScroll={event=>scrolled("preview",event)}
       onContentSizeChange={event=>{if(reader()===splitScroll)height=event.size.height;}}>
       {item=>measuredCell(item,"preview")}
      </List>
    </View>;
  }
  props.modeTarget?.(()=>props.embedded?<View class="flex-row items-center" style={{gap:4}}>{undoButtons()}{modeButton()}</View>:modeButton());props.outlineTarget?.(outline);
  const toolbarButtons=()=><>
      {profile()==="full"&&<>{button("reeflat-heading-1",text("markdown.paragraphStyle"),origin=>void menu(paragraph(),origin),!editable(),true)}{divider()}</>}
      {button("reeflat-bold",text("markdown.bold"),()=>apply(toggleFormat(source(),selection(),"bold")),!editable()||literal())}
      {button("reeflat-italic",text("markdown.italic"),()=>apply(toggleFormat(source(),selection(),"italic")),!editable())}
      {profile()==="full"&&<>
        {button("reeflat-strikethrough",text("markdown.strikethrough"),()=>apply(toggleFormat(source(),selection(),"strike")),!editable()||literal())}
        {button("reeflat-code",text("markdown.inlineCode"),()=>apply(toggleFormat(source(),selection(),"code")),!editable()||literal())}
        {divider()}
      </>}
      {profile()==="full"&&button("reeflat-list",text("markdown.lists"),origin=>void menu(lists(),origin),!editable()||literal(),true)}
      {profile()==="full"&&button("reeflat-quote",text("markdown.quote"),()=>apply(quoteFormat(source(),selection())),!editable()||literal())}
      {button("reeflat-link",text("markdown.link"),()=>apply(link(source(),selection(),"",false,text("markdown.linkText"))),!editable())}
      {profile()==="full"&&button("reeflat-add",text("markdown.insert"),origin=>void menu(insert(),origin),!editable())}
      {props.embedded&&props.tools&&<>{divider()}{props.tools()}</>}
      {profile()==="full"&&cell()&&button("reeflat-table",text("markdown.tableActions"),tableMenu,!editable())}
      {profile()==="full"&&cell()&&button("reeflat-rename",text("markdown.editCell"),origin=>void tableCellEditor(origin),!editable())}
    </>;
  const keys=["mod+b","mod+i","mod+k","mod+shift+x","mod+s",...props.onFind?["mod+f"]:[],...Array.from({length:7},(_,index)=>"mod+alt+"+index)];
  return <View class="flex-1" captureKeys={!composition()&&profile()==="full"?keys:[]} onKeyDown={event=>{
    const {control,platform,shift,alt,altGraph}=event.modifiers,key=event.key.toLowerCase();
    if(event.isComposing||composition()||event.repeat||altGraph||!(control||platform))return;
    if(profile()!=="full")return;
    if(key==="f"&&!alt&&!shift){props.onFind?.();return;}
    if(key==="s"&&!alt&&!shift){props.onSave?.();return;}
    if(!editable())return;
    if(alt&&!shift&&/^[0-6]$/.test(key))apply(key==="0"&&literal()?fence(source(),selection()):headingLevel(source(),selection(),Number(key)));
    else if(!alt&&!shift&&key==="k")apply(link(source(),selection(),"",false,text("markdown.linkText")));
    else if(!alt&&(!shift&&(key==="b"||key==="i")||shift&&key==="x"))apply(toggleFormat(source(),selection(),key==="b"?"bold":key==="i"?"italic":"strike"));
   }} onFileDragEnter={()=>dragging.set(!!props.onFiles&&editable())} onFileDragLeave={()=>dragging.set(false)}
   onFileDrop={event=>{
    dragging.set(false);if(!props.onFiles||!editable())return;
    const files=event.files.flatMap(item=>item.status==="read"&&item.file&&item.file.size>0&&(item.size===0||item.size===item.file.size)?[item.file]:[]);
    props.onFiles(files,!files.length&&!!event.uris.length,event.files.length!==files.length);
   }}
   style={{backgroundColor:tokens()["editor-bg"],borderWidth:dragging()?2:props.embedded?0:1,borderColor:dragging()?tokens().accent:tokens().border,borderRadius:props.embedded?0:8,overflow:"hidden"}}>
    {review()?resolveConflict(review()!):<>
    {toolbar()&&!props.embedded&&<View class="flex-row items-center justify-end" style={{gap:4,paddingHorizontal:12,height:40}}>
      {props.headerControls?.()}{props.status?.()}{props.tools?.()}
      {profile()==="full"&&!props.outlineTarget&&button("reeflat-outline",text("markdown.documentOutline"),()=>headings.set(!headings()))}
      {undoButtons()}
      {props.options?.mode===undefined&&!props.modeTarget&&modeButton()}
    </View>}
    {toolbar()&&props.embedded&&profile()==="compact"&&mode()!=="preview"&&<View class="flex-row items-center" style={{gap:2,marginTop:4}}>{toolbarButtons()}</View>}
    {headings()&&outline()}
    <View class={mode()==="split"?"flex-1 flex-row":"flex-1"} ref={node=>trigger=node} onLayout={event=>{
      const size=event.bounds.size;
      if(size.width>0&&size.height>0){
        if(width&&width!==size.width)keepPosition();
        width=size.width;
      }
    }} style={{padding:profile()==="compact"&&!props.embedded?12:0,marginHorizontal:mode()==="split"?Math.max(6,(props.readingInset??0)*2-28):props.readingInset??0,overflow:"hidden"}}>
      {mode()==="live"?liveBlocks():mode()==="split"?<View class="flex-1" onWheel={()=>claim("source")} onTouchStartCapture={()=>claim("source")} style={{paddingTop:16,paddingHorizontal:14}}>{segmented()?liveBlocks():sourceField()}</View>:mode()==="source"&&(segmented()?liveBlocks():sourceField())}
      {mode()==="preview"?previewList(false):mode()==="split"&&previewList(true)}
    </View>
    {toolbar()&&(!props.embedded||profile()!=="compact"&&mode()!=="preview")&&(props.touch?
      <Scroll horizontal style={{height:45,flexShrink:0,borderTopWidth:1,borderColor:tokens()["border-soft"]}}><View class="flex-row items-center">{toolbarButtons()}</View></Scroll>:
      <View class="flex-row flex-wrap items-center justify-center" style={{gap:2,minHeight:41,borderTopWidth:1,borderColor:tokens()["border-soft"]}}>{toolbarButtons()}</View>)}
    {props.count?props.count(count()):showCount()&&<Text style={{textAlign:"right",height:22,paddingRight:12,fontSize:12,color:tokens()["text-muted"]}}>{count()} {text("markdown.characters")}</Text>}
    </>}
  </View>;
}
