import { computed, untracked, Image, View, Text, Scroll, signal, effect, cleanup, type ViewRef, type ScrollRef } from "nsh";
import { Input, Switch, RichEditor, createRichEditor, history, baseKeymap, setTextSelection, undo, redo, type RichEditorRef, type TextViewImage } from "nsh/base";
import type { JSX } from "nsh/jsx-runtime";
import {appearanceTokens as tokens,semanticIcons} from "../native-appearance";
import { icons } from "../icons";
import { translate,type Language } from "../language";
import { markdownDocument,markdownSource,sharedDraft } from "../adapters";
import type {MarkdownEditorOptions,MarkdownEditorProfile,EditorMode} from "../editor-options";
import {layers,presentLayer} from "../LayerHost";
import {Preview} from "./preview";
import {markdownBlocks,markdownHeadings,previewLimit} from "./structure";
import {replaceSource,treePosition,type Change,type Selection} from "./source";
import {formatImage,imageDimension,imageSpans,type MarkdownImage} from "./image-format";
import {toggleFormat,headingLevel,link,fence,insertBlock,listFormat,quoteFormat,indentLines} from "./formatting";
import {changeTable,markdownTables,tableCellAt,type TableAction} from "./tables";
import {footnote} from "./references";
import {chooseWiki,wikiQuery} from "./completion";
import {offsetForLine,type SourceRange} from "./scroll";

const modeIcons={source:"reeflat-square-code",live:"reeflat-notes",preview:"reeflat-eye",split:"reeflat-split"} as const;
const modeNames={source:"markdown.sourceMode",live:"markdown.livePreview",preview:"markdown.previewMode",split:"markdown.splitView"};
type Action={label:string;checked?:boolean;icon?:keyof typeof icons;disabled?:boolean;run:()=>void};
let nextMenuNumber=0;

export type MarkdownHandle={position:()=>readonly unknown[];mode:()=>EditorMode;insert:(text:string)=>boolean;foldOutline:(folded:boolean)=>void;navigate:(from:number)=>void};
export type EditorTools={resetToken?:string|number;embedded?:boolean;touch?:boolean;readingInset?:number;bind?:(actions:MarkdownHandle)=>void;
 headerControls?:()=>JSX.Element;tools?:()=>JSX.Element;status?:()=>JSX.Element;
 count?:(value:number)=>JSX.Element;modeTarget?:(render:()=>JSX.Element)=>void;outlineTarget?:(render:()=>JSX.Element)=>void;
 outlineQuery?:string;onOutlineNavigate?:()=>void;onSave?:()=>void;onFiles?:(files:File[],reselect:boolean,tooLarge:boolean)=>void;
 onHoverLink?:(target:string,origin:ViewRef,enter:boolean)=>void};
export interface SharedEditorProps extends EditorTools {
  source:string; onChange:(next:string)=>void; label:string;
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
  const active=signal(props.embedded?-1:0), headings=signal(false);
  const draft=sharedDraft(props.source);
  const mode=computed(():EditorMode=>source().length>previewLimit?"source":props.options?.mode??(profile()==="input"?"source":profile()!=="full"&&requested()==="split"?"live":requested()));
  const editable=()=>!props.readOnly&&!composition()&&mode()!=="preview";
  let focusEditor:RichEditorRef|undefined, trigger:ViewRef|undefined, splitScroll:ScrollRef|undefined;
  const scrollRanges=new Map<number,SourceRange>();
  let scrollOwner:"source"|"preview"|undefined,scrollFrame=0,lastScroll=0;
  cleanup(()=>cancelAnimationFrame(scrollFrame));
  function synchronize(pane:"source"|"preview",transfer:()=>void){
    const now=Date.now();
    if(mode()!=="split"||composition()||(scrollOwner&&scrollOwner!==pane&&now-lastScroll<180))return;
    scrollOwner=pane;lastScroll=now;
    cancelAnimationFrame(scrollFrame);
    scrollFrame=requestAnimationFrame(()=>{
      if(mode()==="split"&&!composition()&&scrollOwner===pane){lastScroll=Date.now();transfer();}
    });
  }
  const measuredRanges=()=>markdownBlocks(source()).flatMap(block=>{
    const range=scrollRanges.get(block.from);
    return range&&range.to===block.to+1&&range.height>0?[range]:[];
  });
  effect(()=>{
    const starts=new Set(markdownBlocks(source()).map(block=>block.from));
    for(const start of scrollRanges.keys())if(!starts.has(start))scrollRanges.delete(start);
  });
  const content=createRichEditor({doc:markdownDocument(source()),plugins:[history(),baseKeymap()]});
  const editing=signal<{from:number;tail:number}|undefined>(source().trim()?undefined:{from:0,tail:0});
  function activate(offset:number,value=source()){
    active.set(offset);
    if(!props.embedded||mode()!=="live")return;
    const block=markdownBlocks(value).find(item=>item.from<=offset&&item.to>=offset);
    editing.set({from:block?.from??offset,tail:value.length-(block?.to??offset)});
  }
  const activeSpan=()=>mode()==="live"?markdownBlocks(source()).find(group=>group.from<=active()&&group.to>=active()):undefined;
  let currentSpan:{from:number;to:number}|undefined;
  let synchronizing=false;
  const visibleSource=()=>{
    if(props.embedded&&mode()==="live"&&editing()){
      const {from,tail}=editing()!,to=source().length-tail;
      return {text:source().slice(from,to),from,to};
    }
    const span=activeSpan();return span?{text:span.source,from:span.from,to:span.to}:{text:source(),from:0,to:source().length};};
  effect(()=>{
    const incoming=props.source;
    const next=draft.receive(incoming);
    if(next!==undefined&&next!==source()){if(props.embedded)editing.set(next.trim()?undefined:{from:0,tail:0});source.set(next);}
  });
  effect(()=>{
    const visible=visibleSource();
    currentSpan={from:visible.from,to:visible.to};
    if(content.composing||composition()||markdownSource(content.doc).text===visible.text)return;
    synchronizing=true;
    try{content.setContent(markdownDocument(visible.text)); const bounds=selection();
      content.run(setTextSelection(treePosition(visible.text,bounds.anchor-visible.from),treePosition(visible.text,bounds.head-visible.from)));
    }finally{synchronizing=false;}
  });
  cleanup(()=>{
    props.modeTarget?.(()=>null);props.outlineTarget?.(()=>null);
    void Promise.resolve().then(()=>content.dispose());
  });
  function syncSelection(){
    if(synchronizing)return;
    const snapshot=markdownSource(content.doc),base=currentSpan?.from??0;
    selection.set({anchor:base+snapshot.offset(content.selection.anchor??1),head:base+snapshot.offset(content.selection.head??1)});
  }
  function publish(next:string){draft.input(next,content.redoDepth>0);source.set(next);props.onChange(next);}
  function capture(){
    if(synchronizing||props.readOnly)return;
    const value=markdownSource(content.doc).text,span=currentSpan??{from:0,to:source().length};
    const next=source().slice(0,span.from)+value+source().slice(span.to);
    currentSpan={from:span.from,to:span.from+value.length};if(next!==source())publish(next);
    syncSelection();
    if(!trigger||composition()||content.composing)return;
    if(props.completions&&wikiQuery(next,selection().head))void suggestions(trigger);
    else if(profile()==="full"&&/(^|\n)\/$/.test(next.slice(0,selection().head))&&!literal()){
      const cursor=selection().head;
      void menu([...paragraph(),...lists().slice(0,3),...insert()].map(action=>({...action,run:()=>{
        if(source()!==next||composition())return;
        apply(replaceSource(next,cursor-1,cursor,""),true);action.run();
      }})),trigger);
    }
  }
  function apply(change?:Change,holdFocus=false){
    if(!change||!editable()||content.composing)return;
    selection.set(change.selection);activate(change.selection.head,change.source);publish(change.source);
    const visible=visibleSource();currentSpan={from:visible.from,to:visible.to};
    synchronizing=true;
    try{if(markdownSource(content.doc).text!==visible.text)content.setContent(markdownDocument(visible.text));
      content.run(setTextSelection(treePosition(visible.text,change.selection.anchor-visible.from),treePosition(visible.text,change.selection.head-visible.from)));
    }finally{synchronizing=false;}
    if(!holdFocus)focusEditor?.focus();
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
  function movedSource(offset:number){
    if(mode()!=="split"||!splitScroll||composition())return;
    const position=content.posAtCoords({x:0,y:offset});
    if(position===null&&offset>0)return;
    const at=position===null?0:markdownSource(content.doc).offset(position);
    const target=offset<=0?0:offsetForLine(measuredRanges(),at);
    if(target!==undefined)splitScroll.scrollTo({y:target,animated:false});
  }
  function movedPreview(offset:number){
    if(!focusEditor||composition())return;
    const ranges=measuredRanges();
    const index=ranges.findIndex(range=>offset<range.top+range.height);
    const block=ranges[index];
    if(!block)return;
    const sourceTop=(at:number)=>(content.coordsAtPos(treePosition(source(),at)) as {y:number}|null)?.y;
    const top=sourceTop(block.from),bottom=sourceTop(ranges[index+1]?.from??source().length);
    if(top===undefined||bottom===undefined||!Number.isFinite(top+bottom))return;
    const progress=Math.max(0,(offset-block.top)/block.height);
    focusEditor.setScrollOffset({x:0,y:offset<=0?0:Math.max(0,top+progress*(bottom-top))});
  }
  function sourceField(){
    return <RichEditor class="flex-1" ref={node=>focusEditor=node} editor={content} editable={!props.readOnly} accessibilityLabel={props.label} placeholder={props.options?.placeholder}
      styles={{root:{color:tokens()["editor-text"],backgroundColor:tokens()["editor-bg"],fontSize:parseFloat(tokens()["editor-font-size"]),fontFamily:tokens()["type-font-family"]}}}
      pasteMaxSize={1048576} onPasteFiles={event=>{
       if(!props.onFiles||!editable())return;
       const {files,uris,tooLarge}=event.paste;
       props.onFiles(files.map(item=>new File([new Uint8Array(item.data)],item.name,{type:item.mime})),!files.length&&!!uris.length,!!tooLarge.length);
      }}
      onChange={capture} onSelectionChange={syncSelection} onScroll={event=>synchronize("source",()=>movedSource(event.offset.y))} onFocus={()=>draft.focus(true)}
      onBlur={()=>{const next=draft.focus(false);if(next!==undefined)source.set(next);}}
      onCompositionChange={event=>{composition.set(event.composing);props.onCompositionChange?.(event.composing);if(!event.composing)capture();const next=draft.composition(event.composing);if(next!==undefined)source.set(next);}}/>;
  }
  function preview(value:string,base=0){
    const snapshot=source();
    return <Preview source={value} onHoverLink={props.onHoverLink} onTask={(offset,checked)=>{
      if(props.readOnly||composition()||snapshot!==source()||snapshot.slice(base,base+value.length)!==value)return;
      const change=replaceSource(snapshot,base+offset,base+offset+1,checked?"x":" ");
      if(mode()==="preview")publish(change.source);else apply(change,true);
    }} onLink={props.onLink} image={props.image}
    onImageContext={(image,origin)=>void openImage({...image,from:image.from+base,to:image.to+base},origin)}/>;
  }
  const modes=()=>profile()==="full"?(["live","source","preview","split"] as const):(["live","source","preview"] as const);
  const literal=()=>markdownBlocks(source()).some(block=>block.kind==="codeBlock"&&block.from<=selection().head&&selection().head<=block.to);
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
  const cell=()=>tableCellAt(source(),selection().head);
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
       return <View style={{gap:4}}><Text style={{fontSize:14,color:tokens().text}}>{title}</Text><Input style={{height:36,paddingHorizontal:12,borderRadius:6,borderWidth:1,borderColor:tokens().border,color:tokens().text}} readonly={!allowed()} accessibilityLabel={title} placeholder={text("markdown.auto")}
         value={String(entry()?.[dimension]??"")} onChange={event=>size(dimension,event.value)}/></View>;
      })}
      <View class="flex-row items-center" style={{gap:8}}><Switch disabled={!ratio} checked={proportional()} onChange={event=>proportional.set(event.checked)}/><Text style={{fontSize:14,color:tokens().text}}>{text("markdown.keepProportions")}</Text></View>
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
    const snapshot=source(),cursor=selection().head;
    const found=await props.completions(query.query);
    if(snapshot!==source()||composition())return;
    await menu(found.map(item=>({label:item.label,run:()=>apply(chooseWiki(snapshot,cursor,item.target))})),origin);
  }
  const folded=signal<number[]>([]),dragging=signal(false);
  function navigate(from:number){
    if(composition())return;
    activate(from);selection.set({anchor:from,head:from});props.onOutlineNavigate?.();
    requestAnimationFrame(()=>{if(mode()!=="live")focusEditor?.scrollToPosition(treePosition(source(),from),{block:"start"});focusEditor?.focus();});
  }
  props.bind?.({mode,navigate,position:()=>[source(),selection().anchor,selection().head,composition()],insert(text){
    if(!editable()||content.composing)return false;
    const {anchor,head}=selection();
    apply(replaceSource(source(),Math.min(anchor,head),Math.max(anchor,head),text));return true;
  },foldOutline:fold=>folded.set(fold?markdownHeadings(source()).map(heading=>heading.from):[])});
  function outline(){
    const all=()=>markdownHeadings(source()),query=()=>props.outlineQuery?.trim().toLowerCase()??"";
    const current=()=>all().filter(heading=>heading.from<=selection().head).at(-1)?.from;
    const target=()=>props.touch?44:32;
    return <View>{all().filter(heading=>query()?heading.text.toLowerCase().includes(query()):!all().some(parent=>parent.from<heading.from&&parent.to>heading.from&&folded().includes(parent.from))).map(heading=>
     <View class="flex-row items-center" style={{paddingLeft:(heading.level-1)*12,minHeight:target(),borderRadius:6,backgroundColor:current()===heading.from?tokens()["accent-soft"]:"transparent"}}>
      {all().some(child=>child.from>heading.from&&child.from<heading.to)?button(folded().includes(heading.from)?"reeflat-chevron-right":"reeflat-chevron-down",heading.text,()=>folded.set(folded().includes(heading.from)?folded().filter(value=>value!==heading.from):[...folded(),heading.from])):<View style={{width:target()}}/>}
      <View class="flex-1 justify-center" style={{minHeight:target()}} role="button" focusable onPress={()=>navigate(heading.from)}><Text style={{color:current()===heading.from?tokens().accent:tokens().text,numberOfLines:1,textOverflow:"ellipsis"}}>{heading.text}</Text></View>
     </View>)}</View>;
  }
  const modeButton=()=>button(modeIcons[mode()],text(modeNames[mode()]),origin=>void menu(modes().map(value=>({label:text(modeNames[value]),checked:value===mode(),icon:modeIcons[value],disabled:composition()||value!=="source"&&source().length>previewLimit,run:()=>requested.set(value)})),origin),composition());
  const undoButtons=()=><>
   {button("reeflat-undo",text("markdown.undo"),()=>{content.run(undo());focusEditor?.focus();},!editable()||props.embedded&&!content.undoDepth)}
   {button("reeflat-redo",text("markdown.redo"),()=>{content.run(redo());focusEditor?.focus();},!editable()||props.embedded&&!content.redoDepth)}
  </>;
  const livePreview=(after:boolean)=>markdownBlocks(source()).filter(block=>{
   const span=editing();
   return !span?!after:after?block.from>=source().length-span.tail:block.to<=span.from;
  }).map(group=><View role="button" style={{paddingBottom:group.kind==="heading"?24:group.kind==="paragraph"?20:0}}
    onPress={()=>{if(!props.readOnly)navigate(group.from);}}>{preview(group.source,group.from)}</View>);
  const liveBlocks=()=><Scroll class="flex-1" style={{paddingTop:16}}>
   {livePreview(false)}
   {editing()&&<View style={{height:Math.min(360,28*visibleSource().text.split("\n").length+10)}}>{sourceField()}</View>}
   {livePreview(true)}
   <View style={{height:80}} onPress={()=>navigate(source().length)}/>
  </Scroll>;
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
  const keys=["mod+b","mod+i","mod+k","mod+shift+x","mod+s",...Array.from({length:7},(_,index)=>"mod+alt+"+index)];
  return <View class="flex-1" captureKeys={profile()==="full"&&!composition()?keys:[]} onKeyDown={event=>{
    const {control,platform,shift,alt,altGraph}=event.modifiers,key=event.key.toLowerCase();
    if(event.isComposing||composition()||event.repeat||altGraph||!(control||platform)||profile()!=="full")return;
    if(key==="s"&&!alt&&!shift){props.onSave?.();return;}
    if(!editable())return;
    if(alt&&!shift&&/^[0-6]$/.test(key))apply(key==="0"&&literal()?fence(source(),selection()):headingLevel(source(),selection(),Number(key)));
    else if(!alt&&!shift&&key==="k")apply(link(source(),selection(),"",false,text("markdown.linkText")));
    else if(!alt&&(!shift&&(key==="b"||key==="i")||shift&&key==="x"))apply(toggleFormat(source(),selection(),key==="b"?"bold":key==="i"?"italic":"strike"));
   }} onFileDragEnter={()=>dragging.set(!!props.onFiles&&editable())} onFileDragLeave={()=>dragging.set(false)}
   onFileDrop={event=>{
    dragging.set(false);if(!props.onFiles||!editable())return;
    const files=event.files.flatMap(item=>item.status==="read"&&item.file&&item.file.size>0&&item.file.size<=1048576&&(item.size===0||item.size===item.file.size)?[item.file]:[]);
    props.onFiles(files,!files.length&&!!event.uris.length,event.files.length!==files.length);
   }}
   style={{backgroundColor:tokens()["editor-bg"],borderWidth:dragging()?2:props.embedded?0:1,borderColor:dragging()?tokens().accent:tokens().border,borderRadius:props.embedded?0:8,overflow:"hidden"}}>
    {toolbar()&&!props.embedded&&<View class="flex-row items-center justify-end" style={{gap:4,paddingHorizontal:12,height:40}}>
      {props.headerControls?.()}{props.status?.()}{props.tools?.()}
      {profile()==="full"&&!props.outlineTarget&&button("reeflat-outline",text("markdown.documentOutline"),()=>headings.set(!headings()))}
      {undoButtons()}
      {props.options?.mode===undefined&&!props.modeTarget&&modeButton()}
    </View>}
    {toolbar()&&props.embedded&&profile()==="compact"&&mode()!=="preview"&&<View class="flex-row items-center" style={{gap:2,marginTop:4}}>{toolbarButtons()}</View>}
    {headings()&&outline()}
    <View class={mode()==="split"?"flex-1 flex-row":"flex-1"} ref={node=>trigger=node} style={{padding:profile()==="compact"&&!props.embedded?12:0,marginHorizontal:mode()==="split"?6:props.readingInset??0,overflow:"hidden"}}>
      {props.embedded&&mode()==="live"?liveBlocks():mode()==="live"&&markdownBlocks(source()).length>0?markdownBlocks(source()).map(group=>group.from===activeSpan()?.from?sourceField():<View role="button" onPress={()=>{if(!composition()){active.set(group.from);selection.set({anchor:group.from,head:group.from});}}}>{preview(group.source,group.from)}</View>):mode()==="split"?<View class="flex-1" onTouchStartCapture={()=>scrollOwner="source"} style={{paddingTop:16,paddingHorizontal:14}}>{sourceField()}</View>:mode()!=="preview"&&sourceField()}
      {mode()==="preview"&&<Scroll class="flex-1" accessibilityLabel={text("markdown.markdownPreview")}>{preview(source())}</Scroll>}
      {mode()==="split"&&<Scroll class="flex-1" style={{paddingTop:12,paddingHorizontal:18,borderLeftWidth:1,borderColor:tokens()["border-soft"]}} accessibilityLabel={text("markdown.markdownPreview")} ref={node=>splitScroll=node} onTouchStartCapture={()=>scrollOwner="preview"} onScroll={event=>synchronize("preview",()=>movedPreview(event.offset.y))}>
        <View style={{paddingBottom:24}}>{markdownBlocks(source()).map(block=><View style={{paddingBottom:12}} onLayout={event=>{const bounds=event.bounds;scrollRanges.set(block.from,{from:block.from,to:block.to+1,top:bounds.origin.y,height:bounds.size.height});}}>{preview(block.source,block.from)}</View>)}</View>
      </Scroll>}
    </View>
    {toolbar()&&(!props.embedded||profile()!=="compact"&&mode()!=="preview")&&(props.touch?
      <Scroll horizontal style={{height:45,flexShrink:0,borderTopWidth:1,borderColor:tokens()["border-soft"]}}><View class="flex-row items-center">{toolbarButtons()}</View></Scroll>:
      <View class="flex-row flex-wrap items-center justify-center" style={{gap:2,minHeight:41,borderTopWidth:1,borderColor:tokens()["border-soft"]}}>{toolbarButtons()}</View>)}
    {props.count?props.count(Array.from(source()).length):profile()==="full"&&<Text style={{textAlign:"right",height:22,paddingRight:12,fontSize:12,color:tokens()["text-muted"]}}>{Array.from(source()).length} {text("markdown.characters")}</Text>}
  </View>;
}
