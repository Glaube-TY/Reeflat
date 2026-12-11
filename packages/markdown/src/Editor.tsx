import {translate} from '../../i18n/messages.mts';
import {Icon} from '../../../sdk/plugin/icons-react.js';
import type {MarkdownEditorProfile,MarkdownEditorOptions} from '../../../sdk/plugin';
import {createPortal} from 'react-dom';
import {useLayoutEffect,useEffect,useId,useMemo,useRef,useState,useImperativeHandle,type Ref,type ReactNode,type MouseEvent as ReactMouseEvent} from 'react';
import {notify} from '../../../sdk/plugin/ui.js';
import {DialogTrigger} from '../../../sdk/plugin/dialog-react';
import {SidebarResizeHandle} from '../../../sdk/plugin/sidebar-react.js';
import {sections,foldOutline,sectionButton,sectionFolding} from './sections';
import {markdownTables,editTable,type TableAction} from './tables';
import {structureParser} from './structure';
import {imageSpans,formatImage,imageDimension,type MarkdownImage} from './image-format';
import {observeMarkdownImages} from './images';
import {ContextMenu,useContextMenu,type MenuState} from '../../../sdk/plugin/menu-react';
import {livePreview,liveFocus,sourceChecklist} from './live';
import {basicSetup,minimalSetup,EditorView} from 'codemirror';
import {Compartment,EditorState,EditorSelection,Transaction,type StateCommand} from '@codemirror/state';
import {placeholder} from '@codemirror/view';
import {undo,redo,undoDepth,redoDepth,indentMore,indentLess,isolateHistory} from '@codemirror/commands';
import {markdown,markdownLanguage} from '@codemirror/lang-markdown';
import {HighlightStyle,syntaxHighlighting,foldedRanges,unfoldEffect} from '@codemirror/language';
import {tags} from '@lezer/highlight';
import {previewHTML,previewBlocks,previewLimit,isWebLink,isRelativeLink,checklistChange} from './preview';
import {connectSplitScroll,highlightPosition} from './scroll';
import {sourceDocument,sourceExtensions,sourceText,replaceSource} from './source';
import {formatting,setHeading,setList,toggleQuote,toggleInline,insertLink,insertBlock,toggleCodeBlock,insertFootnote} from './formatting';
import {wikiCompletions,type WikiCompletionProvider} from './completion';
export type {WikiCompletionProvider} from './completion';
import './editor.css';

const themeHighlight=syntaxHighlighting(HighlightStyle.define([
  {tag:[tags.link,tags.labelName,tags.url],color:'var(--rf-accent)'},
  {tag:tags.link,textDecoration:'underline'},
  {tag:tags.heading,color:'var(--rf-editor-text)',fontWeight:'var(--rf-type-weight-strong)'},
  {tag:tags.heading1,class:'rf-markdown-heading1'},
  {tag:tags.heading2,class:'rf-markdown-heading2'},
  {tag:tags.heading3,class:'rf-markdown-heading3'},
  {tag:tags.heading4,class:'rf-markdown-heading4'},
  {tag:tags.heading5,class:'rf-markdown-heading5'},
  {tag:tags.heading6,class:'rf-markdown-heading6'},
  {tag:tags.monospace,fontFamily:'var(--rf-type-code-font-family)'},
  {tag:[tags.meta,tags.comment,tags.contentSeparator],color:'var(--rf-text-muted)'},
  {tag:tags.emphasis,fontStyle:'italic'},
  {tag:tags.strong,fontWeight:'var(--rf-type-weight-strong)'},
  {tag:tags.strikethrough,textDecoration:'line-through'},
  {tag:tags.invalid,color:'var(--rf-danger)'},
]));
const toolShortcuts:Record<string,string>={'reeflat-bold':'Ctrl+B','reeflat-italic':'Ctrl+I','reeflat-strikethrough':'Ctrl+Shift+X','reeflat-link':'Ctrl+K'};
const headingLabels=["markdown.heading1", "markdown.heading2", "markdown.heading3", "markdown.heading4", "markdown.heading5", "markdown.heading6"] as const;
const listLabels=["markdown.bulletList", "markdown.numberedList", "markdown.taskList"] as const;
const tableLabels=["markdown.insertRowAbove", "markdown.insertRowBelow", "markdown.deleteRow", "markdown.insertColumnLeft", "markdown.insertColumnRight", "markdown.deleteColumn", "markdown.alignLeft", "markdown.alignCenter", "markdown.alignRight", "markdown.defaultAlignment"] as const;
const imageAlignmentLabels=["markdown.alignLeft", "markdown.alignCenter", "markdown.alignRight"] as const;
type Mode=NonNullable<MarkdownEditorOptions['mode']>;
const modeIcons:Record<Mode,string>={source:'reeflat-square-code',live:'reeflat-notes',preview:'reeflat-eye',split:'reeflat-split'};
export interface MarkdownHandle {insert:(text:string)=>boolean;foldOutline:(folded:boolean)=>void}
export function Editor({source,onChange,label,resetToken,readOnly=false,profile='full',options,locale='en',preserveExternalUndo=false,protectComposition=false,onCompositionChange,onOpenLink,onResolveImage,onImportFiles,onWikiCompletion,tools,handle,modeTarget,outlineTarget,outlineQuery='',onOutlineNavigate,status,countTarget}:{
  resetToken?:string|number;source:string;onChange:(value:string)=>void;label:string;readOnly?:boolean;profile?:MarkdownEditorProfile;options?:MarkdownEditorOptions;locale?:'zh'|'en';
  protectComposition?:boolean;preserveExternalUndo?:boolean;onCompositionChange?:(active:boolean)=>void;onOpenLink?:(uri:string,reference?:string,wiki?:string)=>Promise<unknown>|void;onResolveImage?:(href:string,reference?:string)=>Promise<string>;
  onImportFiles?:(files:File[])=>Promise<string>;onWikiCompletion?:WikiCompletionProvider;tools?:ReactNode;handle?:Ref<MarkdownHandle>;
  modeTarget?:HTMLElement|null;outlineTarget?:HTMLElement|null;outlineQuery?:string;onOutlineNavigate?:()=>Promise<void>|void;status?:ReactNode;countTarget?:HTMLElement|null;
}){
  const openContextMenu=useContextMenu();
  const previewId='rf-'+useId().replace(/[^a-zA-Z0-9_-]/g,''),openingLink=useRef(false);
  const root=useRef<HTMLDivElement>(null),toolbar=useRef<HTMLDivElement>(null),mount=useRef<HTMLDivElement>(null),view=useRef<EditorView|null>(null);
  const [menu,setMenu]=useState<MenuState|null>(null),live=useRef(new Compartment()),completion=useRef(new Compartment()),completionProvider=useRef(onWikiCompletion);completionProvider.current=onWikiCompletion;
  const preview=useRef<HTMLDivElement>(null),rail=useRef<HTMLDivElement>(null);
  const checklistEditable=useRef(!readOnly),checklistFocus=useRef<{from:number;target:HTMLInputElement}|null>(null);
  const [requestedMode,setMode]=useState<Mode>(profile==='input'?'source':'live'),[composing,setComposing]=useState(false),[history,setHistory]=useState([0,0]);
  const applyingSource=useRef(false),access=useRef(new Compartment()),attributes=useRef(new Compartment()),setup=useRef(new Compartment()),hint=useRef(new Compartment());
  const change=useRef(onChange),protect=useRef(protectComposition),composition=useRef(onCompositionChange),formatTools=useRef(true),currentLocale=useRef(locale),compositionActive=useRef(false);
  const scroll=useRef<ReturnType<typeof connectSplitScroll>|null>(null),revealFrame=useRef(0);
  const restored=useRef<{focus:boolean;anchor:number;head:number;scroll:number}|null>(null);
  const clearHeadingHighlight=useRef<()=>void>(()=>{});
  const outlineElement=useRef<HTMLElement>(null),outlineSync=useRef<()=>void>(()=>{}),[activeHeading,setActiveHeading]=useState<number|null>(null);
  const previewAllowed=source.length<=previewLimit,input=profile==='input',full=profile==='full',zh=locale==='zh';
  const showToolbar=options?.toolbar??!input;
  const mode:Mode=!previewAllowed?'source':options?.mode??(input?'source':requestedMode==='split'&&!full?'live':requestedMode);
  const [outline,setOutline]=useState(false),[sectionInfo,setSectionInfo]=useState({headings:[] as import('./structure').Heading[],folded:new Set<number>(),outline:new Set<number>()});
  const html=useMemo(()=>{if(mode!=='preview'&&mode!=='split')return '';if(!sectionInfo.folded.size)return previewHTML(source,previewId,!readOnly&&!composing,locale);const folded=sectionInfo.headings.filter(heading=>sectionInfo.folded.has(heading.from));return previewBlocks(source,previewId,!readOnly&&!composing,locale).filter(block=>!folded.some(heading=>block.from>=heading.end&&block.from<heading.to)).map(block=>block.html).join('');},[source,mode,previewId,readOnly,composing,locale,sectionInfo]);
  const canEdit=!readOnly&&!composing&&mode!=='preview',editable=useRef(canEdit);
  checklistEditable.current=!readOnly&&!composing;editable.current=canEdit;formatTools.current=showToolbar;currentLocale.current=locale;composition.current=onCompositionChange;protect.current=protectComposition;change.current=onChange;
  const [imageTarget,setImageTarget]=useState<{from:number;to:number;ratio:number}|null>(null),[imageProportional,setImageProportional]=useState(true);
  const [tableCell,setTableCell]=useState<{from:number;row:number;column:number}|null>(null),[cellDraft,setCellDraft]=useState<string|null>(null),cellComposing=useRef(false);
  const importFiles=useRef(onImportFiles),requestSlash=useRef<()=>void>(()=>{}),bookmarks=useRef<{from:number;to:number;valid:boolean}[]>([]);importFiles.current=onImportFiles;
  const insertText=(text:string)=>{const editor=view.current;if(!editor||!editable.current||compositionActive.current||editor.composing)return false;editor.dispatch({changes:{from:editor.state.selection.main.from,to:editor.state.selection.main.to,insert:text},selection:EditorSelection.single(editor.state.selection.main.from+text.length),userEvent:'input.insert',annotations:isolateHistory.of('full')});return true;};
  const foldOutlineTree=(folded:boolean)=>{const editor=view.current;if(!editor||compositionActive.current||editor.composing)return;editor.dispatch({effects:foldOutline.of({folded})});};
  useImperativeHandle(handle,()=>({insert:insertText,foldOutline:foldOutlineTree}));
  const [formats,setFormats]=useState<ReturnType<typeof formatting>|null>(null);
  const command=(run:StateCommand,allowPreview=false)=>{const editor=view.current;if(editor&&(editable.current||allowPreview&&checklistEditable.current)&&!compositionActive.current&&!editor.composing){run(editor);if(mode!=='preview')editor.focus();}};
  const execute=useRef(command);execute.current=command;
  const syncLiveFocus=()=>{const editor=view.current;if(mode==='live'&&editor)queueMicrotask(()=>{if(view.current===editor)editor.dispatch({effects:liveFocus.of(editor.dom.ownerDocument.activeElement===editor.contentDOM)});});};
  useLayoutEffect(()=>{
    if(compositionActive.current)composition.current?.(false);compositionActive.current=false;setComposing(false);bookmarks.current=[];setHistory([0,0]);setTableCell(null);setImageTarget(null);
    const editor=new EditorView({parent:mount.current!,state:EditorState.create({doc:sourceDocument(source),extensions:[sourceExtensions(source),
      setup.current.of(profile==='full'?basicSetup:minimalSetup),live.current.of([]),completion.current.of([]),sections,sectionFolding,markdown({base:markdownLanguage}),themeHighlight,
      access.current.of([EditorState.readOnly.of(readOnly),EditorView.editable.of(!readOnly)]),
      attributes.current.of(EditorView.contentAttributes.of({'aria-label':label,'aria-readonly':String(readOnly),'data-rf-part':'markdown-input',lang:locale})),
      hint.current.of(options?.placeholder?placeholder(options.placeholder):[]),
      EditorView.lineWrapping,EditorView.updateListener.of(update=>{
        if(update.docChanged&&!applyingSource.current&&(protect.current||!update.view.composing))change.current(sourceText(update.state));
        if(update.docChanged){clearHeadingHighlight.current();for(const mark of bookmarks.current){update.changes.iterChangedRanges((from,to)=>{if(mark.from!==mark.to&&from<mark.to&&to>mark.from)mark.valid=false;});const empty=mark.from===mark.to;mark.from=update.changes.mapPos(mark.from,empty?-1:1);mark.to=update.changes.mapPos(mark.to,-1);}setTableCell(old=>old?{...old,from:update.changes.mapPos(old.from,-1)}:null);setImageTarget(old=>old?{...old,from:update.changes.mapPos(old.from,-1),to:update.changes.mapPos(old.to,1)}:null);}
        setSectionInfo(update.state.field(sections));
        if(update.viewportChanged||update.geometryChanged)outlineSync.current();
        if(update.docChanged&&update.transactions.some(transaction=>transaction.isUserEvent('input.type'))&&!applyingSource.current)requestAnimationFrame(()=>requestSlash.current());
        const active=formatting(update.state);setFormats(old=>JSON.stringify(old)===JSON.stringify(active)?old:active);
        const next=[undoDepth(update.state),redoDepth(update.state)];setHistory(old=>old[0]===next[0]&&old[1]===next[1]?old:next);
        if((update.selectionSet||update.docChanged)&&update.view.hasFocus){
          cancelAnimationFrame(revealFrame.current);
          revealFrame.current=requestAnimationFrame(()=>scroll.current?.reveal(editor.state.selection.main.head));
        }
      })]})});
    const composing=()=>{compositionActive.current=true;setComposing(true);composition.current?.(true);};
    const composed=()=>queueMicrotask(()=>{if(view.current===editor){compositionActive.current=false;setComposing(false);change.current(sourceText(editor.state));composition.current?.(false);}});
    const shortcut=(event:KeyboardEvent)=>{
      if(!formatTools.current||!(event.ctrlKey||event.metaKey)||event.isComposing||compositionActive.current||editor.composing)return;
      const key=event.key.toLowerCase();let run:StateCommand|undefined;
      if(event.altKey&&!event.shiftKey&&/^[0-6]$/.test(key))run=key==='0'&&formatting(editor.state).codeBlock?toggleCodeBlock:setHeading(Number(key));
      else if(!event.altKey&&!event.shiftKey)run=key==='b'?toggleInline('bold'):key==='i'?toggleInline('italic'):key==='k'?insertLink(false,translate(currentLocale.current, 'markdown.linkText')):undefined;
      else if(!event.altKey&&event.shiftKey&&key==='x')run=toggleInline('strike');
      if(run){event.preventDefault();execute.current(run);}
    };
    editor.contentDOM.addEventListener('compositionstart',composing);editor.contentDOM.addEventListener('compositionend',composed);editor.contentDOM.addEventListener('keydown',shortcut);
    view.current=editor;
    if(restored.current){const saved=restored.current;restored.current=null;editor.dispatch({selection:EditorSelection.single(Math.min(saved.anchor,editor.state.doc.length),Math.min(saved.head,editor.state.doc.length))});editor.scrollDOM.scrollTop=saved.scroll;if(saved.focus)editor.focus();}
    setFormats(formatting(editor.state));setSectionInfo(editor.state.field(sections));
    const pane=root.current!,check=(event:Event)=>{
      const target=event.target;if(!(target instanceof HTMLInputElement)||!target.matches('input[type=checkbox][data-rf-task-from]')||!pane.contains(target))return;
      const restore=()=>{target.checked=target.dataset.rfTaskChecked==='true';};
      if(!checklistEditable.current||compositionActive.current||editor.composing||editor.state.readOnly){restore();return;}
      const from=Number(target.dataset.rfTaskFrom),edit=checklistChange(editor.state.doc.toString(),from,target.checked);
      if(!edit){restore();return;}
      checklistFocus.current=target===target.ownerDocument.activeElement?{from,target}:null;
      editor.dispatch({changes:edit,effects:liveFocus.of(false),annotations:[Transaction.userEvent.of('input.checklist'),isolateHistory.of('full')]});
    };
    const historyKey=(event:KeyboardEvent)=>{
      const target=event.target;if(!(target instanceof HTMLInputElement)||!target.matches('input[type=checkbox][data-rf-task-from]')||!(event.ctrlKey||event.metaKey)||event.altKey||event.isComposing)return;
      const key=event.key.toLowerCase(),run=key==='z'?(event.shiftKey?redo:undo):key==='y'&&!event.shiftKey?redo:null;if(!run)return;
      event.preventDefault();event.stopPropagation();if(!checklistEditable.current||compositionActive.current||editor.composing||editor.state.readOnly)return;
      checklistFocus.current={from:Number(target.dataset.rfTaskFrom),target};run(editor);
    };
    pane.addEventListener('change',check);pane.addEventListener('keydown',historyKey,true);
    return()=>{restored.current={focus:editor.hasFocus,anchor:editor.state.selection.main.anchor,head:editor.state.selection.main.head,scroll:editor.scrollDOM.scrollTop};pane.removeEventListener('change',check);pane.removeEventListener('keydown',historyKey,true);view.current=null;cancelAnimationFrame(revealFrame.current);editor.contentDOM.removeEventListener('compositionstart',composing);editor.contentDOM.removeEventListener('compositionend',composed);editor.contentDOM.removeEventListener('keydown',shortcut);editor.destroy();};
  },[resetToken]);
  useEffect(()=>{
    const editor=view.current;
    if(editor&&sourceText(editor.state)!==source&&!editor.composing&&!compositionActive.current){
      applyingSource.current=true;
      try{for(const transaction of replaceSource(editor.state,source,setup.current,full?basicSetup:minimalSetup,preserveExternalUndo))editor.dispatch(transaction);}
      finally{applyingSource.current=false;}
    }
  },[source,resetToken,preserveExternalUndo]);
  useEffect(()=>{view.current?.dispatch({effects:access.current.reconfigure([EditorState.readOnly.of(readOnly),EditorView.editable.of(!readOnly)])});},[readOnly,resetToken]);
  useEffect(()=>{view.current?.dispatch({effects:attributes.current.reconfigure(EditorView.contentAttributes.of({'aria-label':label,'aria-readonly':String(readOnly),'data-rf-part':'markdown-input',lang:locale}))});},[label,readOnly,locale,resetToken]);
  useEffect(()=>{view.current?.dispatch({effects:hint.current.reconfigure(options?.placeholder?placeholder(options.placeholder):[])});},[options?.placeholder,resetToken]);
  useEffect(()=>{view.current?.dispatch({effects:setup.current.reconfigure(full?basicSetup:minimalSetup)});},[full,resetToken]);
  useEffect(()=>{view.current?.dispatch({effects:completion.current.reconfigure(canEdit&&onWikiCompletion?wikiCompletions(onWikiCompletion,zh,()=>editable.current&&!compositionActive.current&&completionProvider.current===onWikiCompletion):[])});},[onWikiCompletion,canEdit,zh,resetToken]);
  useLayoutEffect(()=>{
    const editor=view.current;if(!editor)return;
    editor.requestMeasure();
    if(mode!=='split')return;
    const connection=connectSplitScroll(editor,preview.current!,rail.current!);scroll.current=connection;
    return()=>{scroll.current=null;connection.destroy();};
  },[mode,html,resetToken]);
  useLayoutEffect(()=>{
    const editor=view.current;if(editor)editor.dispatch({effects:[live.current.reconfigure(mode==='live'?livePreview(previewId,locale):!input&&(mode==='source'||mode==='split')?sourceChecklist():[]),liveFocus.of(editor.dom.ownerDocument.activeElement===editor.contentDOM)]});
  },[mode,previewId,locale,input,resetToken]);
  useLayoutEffect(()=>()=>clearHeadingHighlight.current(),[mode]);
  useLayoutEffect(()=>{
    const editor=view.current;if(!editor||mode!=='preview'&&mode!=='split')return;
    for(const heading of sectionInfo.headings){
      if(heading.end>=heading.to)continue;
      const node=preview.current?.querySelector<HTMLElement>('h'+heading.level+'[data-rf-source-line="'+(editor.state.doc.lineAt(heading.from).number-1)+'"]');
      if(node){node.querySelector('[data-rf-fold]')?.remove();node.setAttribute('aria-label',heading.text);const button=sectionButton(editor,heading.from,locale);button.disabled=composing;node.prepend(button);}
    }
  },[html,sectionInfo.headings,sectionInfo.folded,mode,locale,composing]);
  useLayoutEffect(()=>{
    const editor=view.current,pane=mode==='preview'?preview.current:editor?.scrollDOM;if(!editor||!pane||!full)return;
    let frame=0;
    const sync=()=>{
      frame=0;const bounds=pane.getBoundingClientRect(),headings=editor.state.field(sections).headings;let active:number|null=null;
      for(const heading of headings){
        let hidden=false;foldedRanges(editor.state).between(heading.from,heading.from,(from,to)=>{if(from<heading.from&&to>heading.from)hidden=true;});if(hidden)continue;
        const element=mode==='preview'?pane.querySelector<HTMLElement>('h'+heading.level+'[data-rf-source-line="'+(editor.state.doc.lineAt(heading.from).number-1)+'"]'):null;
        if(mode==='preview'&&!element)continue;
        const block=element?null:editor.lineBlockAt(heading.from),top=element?element.getBoundingClientRect().top:editor.documentTop+block!.top,bottom=element?element.getBoundingClientRect().bottom:top+block!.height;
        if(top>=bounds.bottom)break;
        active=heading.from;if(bottom>bounds.top+1)break;
      }
      setActiveHeading(active);
    };
    const schedule=()=>{if(!frame)frame=requestAnimationFrame(sync);};outlineSync.current=schedule;
    pane.addEventListener('scroll',schedule,{passive:true});const observer=new ResizeObserver(schedule);observer.observe(pane);observer.observe(mode==='preview'?pane.firstElementChild!:editor.contentDOM);schedule();
    return()=>{outlineSync.current=()=>{};cancelAnimationFrame(frame);observer.disconnect();pane.removeEventListener('scroll',schedule);};
  },[mode,sectionInfo.headings,sectionInfo.folded,html,full,resetToken]);
  useLayoutEffect(()=>{
    for(const input of root.current?.querySelectorAll<HTMLInputElement>('input[type=checkbox][data-rf-task-from]')??[])input.disabled=!checklistEditable.current;
    const request=checklistFocus.current;if(!request)return;checklistFocus.current=null;
    const doc=request.target.ownerDocument;if(doc.activeElement===doc.body||doc.activeElement===request.target)root.current?.querySelector<HTMLInputElement>('input[data-rf-task-from="'+request.from+'"]')?.focus({preventScroll:true});
  },[source,html,readOnly,composing]);
  useLayoutEffect(()=>{
    const element=toolbar.current;if(!element||!full||!showToolbar)return;
    const panes=root.current!.querySelector<HTMLElement>('.rf-markdown-panes')!;
    const strip=element.querySelector<HTMLElement>('.rf-markdown-tools');
    const updateEdges=()=>{
      if(!strip)return;
      const offset=Math.abs(strip.scrollLeft);
      strip.toggleAttribute('data-rf-scroll-before',offset>1);
      strip.toggleAttribute('data-rf-scroll-after',strip.scrollWidth-strip.clientWidth-offset>1);
    };
    const observer=new ResizeObserver(()=>{
      root.current?.style.setProperty('--rf-markdown-bottom-space',(element.getBoundingClientRect().height+48)+'px');
      root.current?.style.setProperty('--rf-markdown-viewport-height',panes.clientHeight+'px');
      updateEdges();
    });
    observer.observe(element);observer.observe(panes);
    if(strip){observer.observe(strip);for(const group of strip.children)observer.observe(group);strip.addEventListener('scroll',updateEdges,{passive:true});}
    return()=>{observer.disconnect();strip?.removeEventListener('scroll',updateEdges);};
  },[full,showToolbar]);
  useEffect(()=>{setMenu(null);},[options?.mode,showToolbar]);
  useEffect(()=>{const node=root.current;if(!node||!onResolveImage)return;return observeMarkdownImages(node,onResolveImage,()=>view.current?.requestMeasure());},[onResolveImage]);
  useEffect(()=>{const node=root.current;if(!node||input)return;
    const receive=(event:ClipboardEvent|DragEvent)=>{const editor=view.current,files=Array.from(('clipboardData' in event?event.clipboardData:event.dataTransfer)?.files??[]);if(!files.length||!editor||!(event.target instanceof Node)||!editor.contentDOM.contains(event.target)&&!(event instanceof DragEvent&&preview.current?.contains(event.target)))return;event.preventDefault();event.stopPropagation();if(!importFiles.current||!editable.current||compositionActive.current||editor.composing)return;
      if(event instanceof DragEvent){const element=event.target instanceof Element?event.target:null,line=element?.closest<HTMLElement>('[data-rf-source-line]')?.dataset.rfSourceLine,at=editor.contentDOM.contains(event.target as Node)?editor.posAtCoords({x:event.clientX,y:event.clientY}):line===undefined?null:editor.state.doc.line(Math.min(editor.state.doc.lines,Number(line)+1)).from;if(at!==null)editor.dispatch({selection:{anchor:at}});}
      const range=editor.state.selection.main,mark={from:range.from,to:range.to,valid:true};bookmarks.current.push(mark);
      void importFiles.current(files).then(text=>{if(!text)return;if(view.current!==editor||!mark.valid||!editable.current||compositionActive.current||editor.composing){notify(translate(zh, "markdown.filesImportedIntoTheLibraryInsertThemWhen"),{key:'markdown-import',tone:'info'});return;}editor.dispatch({changes:{from:mark.from,to:mark.to,insert:text},selection:{anchor:mark.from+text.length},userEvent:'input.attachment',annotations:isolateHistory.of('full')});}).catch(()=>notify(translate(zh, "markdown.importIncompleteCheckItsStatusInTheResource"),{key:'markdown-import',tone:'error'})).finally(()=>{bookmarks.current=bookmarks.current.filter(value=>value!==mark);});
    };const over=(event:DragEvent)=>{if(importFiles.current&&editable.current&&event.dataTransfer?.types.includes('Files'))event.preventDefault();};node.addEventListener('paste',receive,true);node.addEventListener('drop',receive,true);node.addEventListener('dragover',over);return()=>{node.removeEventListener('paste',receive,true);node.removeEventListener('drop',receive,true);node.removeEventListener('dragover',over);};
  },[input,zh]);
  const openPreviewLink=(event:ReactMouseEvent<HTMLDivElement>)=>{
    const element=event.target instanceof Element?event.target:null;
    const cell=element?.closest<HTMLElement>('[data-rf-table-column]');if(cell)setTableCell({from:Number(cell.dataset.rfTableFrom),row:Number(cell.dataset.rfTableRow),column:Number(cell.dataset.rfTableColumn)});else if(!element?.closest('.rf-markdown-toolbar,[data-rf-part=context-menu],dialog'))setTableCell(null);
    const pane=event.currentTarget,target=event.target,anchor=target instanceof Element?target.closest<HTMLAnchorElement>('a[href]'):null;
    if(!pane||!anchor||!pane.contains(anchor)||event.button>1)return;
    event.preventDefault();const uri=anchor.getAttribute('href')??'';
    if(uri.startsWith('#')){
      try{const destination=pane.querySelector<HTMLElement>('#'+CSS.escape(decodeURIComponent(uri.slice(1))));if(destination){destination.tabIndex=-1;destination.scrollIntoView({block:'center'});destination.focus({preventScroll:true});}else if(mode==='live'&&view.current){const id=decodeURIComponent(uri.slice(1)),editor=view.current,block=previewBlocks(editor.state.doc.toString(),previewId).find(value=>value.html.includes('id='+String.fromCharCode(34)+id+String.fromCharCode(34)));if(block){editor.dispatch({selection:{anchor:block.from},scrollIntoView:true});editor.focus();}}}catch{}
      return;
    }
    if(!isWebLink(uri)&&!isRelativeLink(uri)||openingLink.current)return;
    const document=pane.ownerDocument,wiki=anchor.dataset.rfWikilink,failed=()=>notify(wiki?(translate(zh, "markdown.cannotOpenTheNoteCheckItsNameOr")):(translate(zh, "markdown.cannotOpenTheLinkCheckThisViewS")),{document,key:'markdown-link-'+previewId,tone:'error',duration:5000});
    if(!onOpenLink){failed();return;}
    openingLink.current=true;void Promise.resolve().then(()=>onOpenLink(uri,anchor.dataset.rfReference,wiki)).catch(failed).finally(()=>{openingLink.current=false;});
  };
  const modeName=(value:Mode)=>value==='source'?(translate(zh, "markdown.sourceMode")):value==='live'?(translate(zh, "markdown.livePreview")):value==='preview'?(translate(zh, "markdown.previewMode")):(translate(zh, "markdown.splitView"));
  const showModes=(anchor:HTMLButtonElement)=>{
    if(menu){setMenu(null);return;}
    setMenu({x:0,y:0,anchor,returnFocus:anchor,label:translate(zh, "markdown.editorMode"),actions:(full?['live','source','preview','split'] as Mode[]:['live','source','preview'] as Mode[]).map(value=>({
      key:value,label:modeName(value),icon:modeIcons[value],checked:value===mode,disabled:composing||value!=='source'&&!previewAllowed,run:()=>setMode(value),
    }))});
  };
  const openMenu=(anchor:HTMLButtonElement,label:string,actions:MenuState['actions'])=>{if(menu){setMenu(null);return;}setMenu({x:0,y:0,anchor,returnFocus:anchor,label,actions});};
  const blockLabel=formats?.codeBlock?(translate(zh, "markdown.codeBlock")):formats?.heading===null?(translate(zh, "markdown.mixed")):formats?.heading?'H'+formats.heading:(translate(zh, "markdown.text"));
  const blockMenu=translate(zh, "markdown.paragraphStyle"),listMenu=translate(zh, "markdown.lists"),insertMenu=translate(zh, "markdown.insert");
  const blockActions:MenuState['actions']=[{key:'text',label:translate(zh, "markdown.paragraph"),icon:'reeflat-pilcrow',checked:!formats?.codeBlock&&formats?.heading===0,run:()=>command(formats?.codeBlock?toggleCodeBlock:setHeading(0))},...Array.from({length:6},(_,i)=>({key:'h'+(i+1),label:translate(locale, headingLabels[i]),icon:'reeflat-heading-'+(i+1),checked:formats?.heading===i+1,disabled:formats?.codeBlock,run:()=>command(setHeading(i+1))}))];
  const listActions:MenuState['actions']=[...(['bullet','ordered','task'] as const).map((kind,i)=>({key:kind,label:translate(locale, listLabels[i]),icon:['reeflat-list','reeflat-list-ordered','reeflat-square-check'][i],checked:formats?.list===kind,run:()=>command(setList(kind))})),{key:'indent',label:translate(zh, "markdown.indent"),group:'indent',icon:'reeflat-arrow-up-wide-narrow',run:()=>command(indentMore)},{key:'outdent',label:translate(zh, "markdown.outdent"),group:'indent',icon:'reeflat-arrow-up-wide-narrow',run:()=>command(indentLess)}];
  const column=translate(zh, "markdown.column1"),table='| '+column+' | '+(translate(zh, "markdown.column2"))+' |\n| --- | --- |\n| '+(translate(zh, "markdown.text2"))+' | '+(translate(zh, "markdown.text2"))+' |';
  const insertActions:MenuState['actions']=[{key:'code',label:translate(zh, "markdown.codeBlock"),icon:'reeflat-square-code',checked:formats?.codeBlock,run:()=>command(toggleCodeBlock)},{key:'table',label:translate(zh, "markdown.table"),icon:'reeflat-table',disabled:formats?.codeBlock,run:()=>command(insertBlock(table,2,column.length))},{key:'rule',label:translate(zh, "markdown.horizontalRule"),icon:'reeflat-minus',disabled:formats?.codeBlock,run:()=>command(insertBlock('---'))},{key:'image',label:translate(zh, "markdown.webImage"),icon:'reeflat-image',disabled:formats?.codeBlock,run:()=>command(insertLink(true,translate(zh, "markdown.imageDescription")))},{key:'footnote',label:translate(zh, "markdown.footnote"),icon:'reeflat-notes',disabled:formats?.codeBlock,run:()=>command(insertFootnote)}];
  const finishCellComposition=(value:string)=>{if(!cellComposing.current)return;cellComposing.current=false;compositionActive.current=false;const editor=view.current;if(editor&&editable.current&&tableCell){editTable(tableCell.from,tableCell.row,tableCell.column,'cell',value)(editor);setCellDraft(null);}else setCellDraft(value);composition.current?.(false);};
  const imageSource=view.current?.state.doc.toString()??source.replace(/\r\n?/g,'\n');
  const selectedImage=imageTarget?imageSpans(imageSource,structureParser.parse(imageSource,{})).find(image=>image.from===imageTarget.from&&image.to===imageTarget.to):undefined;
  const changeImage=(from:number,patch:Partial<Pick<MarkdownImage,'width'|'height'|'align'>>)=>{const editor=view.current;if(!editor||!editable.current||compositionActive.current||editor.composing)return;const text=editor.state.doc.toString(),image=imageSpans(text,structureParser.parse(text,{})).find(image=>image.from===from);if(!image)return;editor.dispatch({changes:{from:image.from,to:image.to,insert:formatImage({...image,...patch})},effects:liveFocus.of(false),userEvent:'input.image',annotations:isolateHistory.of('full')});};
  const resizeImage=(dimension:'width'|'height',value:string)=>{if(!imageTarget||!selectedImage)return;const size=value===''?undefined:imageDimension(value);if(value!==''&&size===undefined)return;const patch:Partial<Pick<MarkdownImage,'width'|'height'>>={[dimension]:size};if(imageProportional&&size&&imageTarget.ratio>0){const other=Math.max(1,Math.round(dimension==='width'?size/imageTarget.ratio:size*imageTarget.ratio));if(other>32768)return;patch[dimension==='width'?'height':'width']=other;}changeImage(imageTarget.from,patch);};
  const imageContext=(event:ReactMouseEvent<HTMLDivElement>)=>{const node=(event.target as Element).closest<HTMLImageElement>('img[data-rf-image-from]');if(!node||!full||!showToolbar||mode==='source')return false;event.preventDefault();const from=Number(node.dataset.rfImageFrom),to=Number(node.dataset.rfImageTo),text=view.current?.state.doc.toString()??'',image=imageSpans(text,structureParser.parse(text,{})).find(image=>image.from===from&&image.to===to);if(!image)return true;setImageTarget({from,to,ratio:image.width&&image.height?image.width/image.height:node.naturalWidth/Math.max(1,node.naturalHeight)||(imageTarget?.from===from?imageTarget.ratio:0)});setImageProportional(true);openContextMenu({x:event.clientX,y:event.clientY,label:translate(zh, "markdown.imageLayout"),returnFocus:node,actions:[...(['left','center','right'] as const).map((align,index)=>({key:align,label:translate(locale, imageAlignmentLabels[index]),checked:(image.align??'left')===align,disabled:!canEdit,run:()=>changeImage(from,{align})})),{key:'size',group:'size',label:translate(zh, "markdown.resizeImage"),icon:'reeflat-image',disabled:!canEdit,run:()=>root.current?.querySelector<HTMLButtonElement>('[data-rf-command=image-size]')?.click()}]});return true;};
  const activeTable=tableCell?markdownTables(view.current?.state.doc.toString()??'').find(value=>value.from===tableCell.from):undefined;
  const tableActions=(cell:{from:number;row:number;column:number}):MenuState['actions']=>{const value=markdownTables(view.current?.state.doc.toString()??'').find(value=>value.from===cell.from);return (['row-before','row-after','row-delete','column-before','column-after','column-delete','left','center','right','none'] as TableAction[]).map((action,i)=>({key:action,label:translate(locale, tableLabels[i]),group:i<3?'row':i<6?'column':'align',checked:i>=6?value?.align[cell.column]===action:undefined,disabled:!canEdit||!value||action==='row-delete'&&(cell.row===0||value.rows.length<=2)||action==='column-delete'&&value.align.length<=1,run:()=>{const editor=view.current;if(editor&&editable.current)editTable(cell.from,cell.row,cell.column,action)(editor);}}));};
  requestSlash.current=()=>{const editor=view.current;if(!editor||!editor.hasFocus||!full||!showToolbar||!editable.current||compositionActive.current||editor.composing||menu||formatting(editor.state).codeBlock)return;const range=editor.state.selection.main,line=editor.state.doc.lineAt(range.head);if(!range.empty||!/^ {0,3}\/$/.test(line.text)||range.head!==line.to)return;const at=range.head-1,box=editor.coordsAtPos(range.head);if(!box)return;
    const commands:{key:string;label:string;run:StateCommand}[]=[{key:'text',label:translate(zh, "markdown.paragraph"),run:setHeading(0)},...Array.from({length:6},(_,i)=>({key:'heading-'+(i+1),label:translate(locale, headingLabels[i]),run:setHeading(i+1)})),...(['bullet','ordered','task'] as const).map((kind,i)=>({key:kind,label:translate(locale, listLabels[i]),run:setList(kind)})),{key:'quote',label:translate(zh, "markdown.quote"),run:toggleQuote},{key:'code',label:translate(zh, "markdown.codeBlock"),run:toggleCodeBlock},{key:'table',label:translate(zh, "markdown.table"),run:insertBlock(table,2,column.length)},{key:'rule',label:translate(zh, "markdown.horizontalRule"),run:insertBlock('---')},{key:'image',label:translate(zh, "markdown.webImage"),run:insertLink(true,translate(zh, "markdown.imageDescription"))},{key:'footnote',label:translate(zh, "markdown.footnote"),run:insertFootnote}];
    const expected=editor.state.doc,remove=()=>editor.state.changes({from:at,to:at+1});
    const actions:MenuState['actions']=commands.map(action=>({key:action.key,label:action.label,keywords:action.key,run:()=>{if(view.current!==editor||!editable.current||editor.state.doc!==expected)return;const base=remove(),next=editor.state.update({changes:base,selection:{anchor:at}}).state;let changes=base,selection=next.selection;const accepted=action.run({state:next,dispatch:transaction=>{changes=changes.compose(transaction.changes);selection=transaction.state.selection;}});if(accepted){editor.dispatch({changes,selection,userEvent:'input.slash',annotations:isolateHistory.of('full')});editor.focus();}}}));
    for(const [key,label] of [['asset',translate(zh, "markdown.imagesAndAttachments")],['note-reference',translate(zh, "markdown.noteWikilink")]])if(root.current?.querySelector('[data-rf-command='+key+']'))actions.push({key,label,run:()=>{if(view.current!==editor||!editable.current||editor.state.doc!==expected)return;editor.dispatch({changes:remove(),selection:{anchor:at},userEvent:'input.slash',annotations:isolateHistory.of('full')});root.current?.querySelector<HTMLButtonElement>('[data-rf-command='+key+']')?.click();}});
    setMenu({x:box.left,y:box.bottom,label:translate(zh, "markdown.slashCommands"),search:translate(zh, "markdown.searchCommands"),returnFocus:editor.contentDOM,actions});
  };
  const goToHeading=async(from:number)=>{
    const editor=view.current;if(!editor)return;
    if(onOutlineNavigate){await onOutlineNavigate();if(view.current!==editor)return;}
    clearHeadingHighlight.current();
    const previewSelector=':is(h1,h2,h3,h4,h5,h6)[data-rf-source-line="'+(editor.state.doc.lineAt(from).number-1)+'"]';
    const hidden:ReturnType<typeof unfoldEffect.of>[]=[];foldedRanges(editor.state).between(from,from,(start,to)=>{if(start<from&&to>from)hidden.push(unfoldEffect.of({from:start,to}));});
    editor.dispatch({effects:hidden,selection:{anchor:from},scrollIntoView:false});
    requestAnimationFrame(()=>{
      if(view.current!==editor||root.current?.dataset.mode!==mode||editor.state.selection.main.head!==from)return;
      if(mode==='preview'){
        const node=preview.current?.querySelector<HTMLElement>(previewSelector);
        if(node&&preview.current){preview.current.scrollTop+=node.getBoundingClientRect().top-preview.current.getBoundingClientRect().top;clearHeadingHighlight.current=highlightPosition(node);}
      }else{
        editor.dispatch({effects:EditorView.scrollIntoView(from,{y:'start',yMargin:0})});
        requestAnimationFrame(()=>{
          if(view.current!==editor||root.current?.dataset.mode!==mode||editor.state.selection.main.head!==from)return;
          const point=editor.domAtPos(from),node=point.node.nodeType===Node.ELEMENT_NODE?point.node as HTMLElement:point.node.parentElement;
          const line=node?.closest<HTMLElement>('.cm-line')??editor.contentDOM.querySelector<HTMLElement>('.rf-markdown-live-block[data-rf-source-from="'+from+'"]');
          const clears:(()=>void)[]=[];
          if(line){editor.scrollDOM.scrollTop+=line.getBoundingClientRect().top-editor.scrollDOM.getBoundingClientRect().top;clears.push(highlightPosition(line));}
          const target=mode==='split'?preview.current?.querySelector<HTMLElement>(previewSelector):null;if(target)clears.push(highlightPosition(target));
          clearHeadingHighlight.current=()=>clears.forEach(clear=>clear());
        });
      }
    });
  };
  const tool=(label:string,icon:string,action:()=>void,disabled=!canEdit,pressed?:boolean)=><button type="button" title={label+(toolShortcuts[icon]?' · '+toolShortcuts[icon]:'')} aria-label={label} aria-pressed={pressed} disabled={disabled}
    onMouseDown={event=>event.preventDefault()} onClick={action}><Icon name={icon} size={16}/></button>;
  const outlineVisible=full&&(outlineTarget!==undefined?!!outlineTarget:outline);
  const outlineNeedle=outlineVisible?outlineQuery.trim().normalize('NFC').toLocaleLowerCase():'',matchedHeadings=outlineNeedle?sectionInfo.headings.filter(heading=>heading.text.normalize('NFC').toLocaleLowerCase().includes(outlineNeedle)):[];
  const outlineHeadings=sectionInfo.headings.filter(heading=>(!outlineNeedle||matchedHeadings.some(match=>match.from>=heading.from&&match.from<heading.to))&&!sectionInfo.headings.some(parent=>sectionInfo.outline.has(parent.from)&&heading.from>parent.from&&heading.from<parent.to));
  useEffect(()=>{
    if(!outlineNeedle)return;
    const effects=sectionInfo.headings.filter(parent=>sectionInfo.outline.has(parent.from)&&matchedHeadings.some(match=>match.from>parent.from&&match.from<parent.to)).map(parent=>foldOutline.of({from:parent.from,folded:false}));
    if(effects.length)view.current?.dispatch({effects});
  },[outlineNeedle,sectionInfo.headings]);
  const activeOutline=outlineHeadings.find(heading=>heading.from===activeHeading)??outlineHeadings.filter(heading=>activeHeading!==null&&heading.from<activeHeading&&heading.to>activeHeading).at(-1);
  useEffect(()=>{
    if(!outlineVisible||activeHeading===null)return;
    const frame=requestAnimationFrame(()=>outlineElement.current?.querySelector<HTMLElement>('[aria-current=location]')?.scrollIntoView({block:'nearest'}));return()=>cancelAnimationFrame(frame);
  },[activeHeading,outlineVisible]);
  const outlineContent=outlineVisible&&<aside ref={outlineElement} className="rf-markdown-outline" data-embedded={outlineTarget!==undefined||undefined} aria-label={translate(zh, "markdown.documentOutline")}>{outlineTarget===undefined&&<div><strong>{translate(zh, "markdown.outline")}</strong><button type="button" title={translate(zh, "markdown.expandAll")} aria-label={translate(zh, "markdown.expandAll")} onClick={()=>foldOutlineTree(false)}><Icon name="reeflat-expand" size={16}/></button></div>}<nav aria-label={translate(zh, "markdown.headingHierarchy")}>{outlineHeadings.length?outlineHeadings.map(heading=>{const children=sectionInfo.headings.some(child=>child.from>heading.from&&child.from<heading.to),open=!sectionInfo.outline.has(heading.from);return <div key={heading.from} style={{paddingInlineStart:'calc('+String(heading.level-1)+' * var(--rf-note-tree-indent))'}}>{children?<button type="button" aria-label={(open?(translate(zh, "markdown.fold")):(translate(zh, "markdown.expand")))+heading.text} aria-expanded={open} disabled={composing} onClick={()=>view.current?.dispatch({effects:foldOutline.of({from:heading.from,folded:open})})}><Icon name={open?'reeflat-chevron-down':'reeflat-chevron-right'} size={14}/></button>:<span className="rf-markdown-outline-spacer"/>}<button type="button" title={heading.text} aria-current={activeOutline?.from===heading.from?'location':undefined} onClick={()=>goToHeading(heading.from)}>{heading.text||'#'.repeat(heading.level)}</button></div>;}):<p>{outlineNeedle?(translate(zh, "markdown.noMatchingHeadings")):(translate(zh, "markdown.noHeadings"))}</p>}</nav>{outlineTarget===undefined&&<SidebarResizeHandle name="markdown-outline-sidebar" label={translate(zh, "markdown.resizeOutline")} min={120} max={400}/>}</aside>;
  const modeControl=options?.mode===undefined&&<button className="rf-markdown-mode" type="button" aria-label={(translate(zh, "markdown.editorMode2"))+modeName(mode)} title={modeName(mode)} aria-haspopup="menu" aria-expanded={menu?.label===(translate(zh, "markdown.editorMode"))} disabled={composing} onClick={event=>showModes(event.currentTarget)}><Icon name={modeIcons[mode]} size={18}/></button>;
  const fullControls=<div className="rf-markdown-controls" data-rf-part="markdown-controls" role="group" aria-label={translate(zh, "markdown.editorActions")}>{outlineTarget===undefined&&<button className="rf-markdown-outline-toggle" type="button" title={translate(zh, "markdown.documentOutline")} aria-label={translate(zh, "markdown.documentOutline")} aria-pressed={outline} onClick={()=>setOutline(value=>!value)}><Icon name="reeflat-outline" size={18}/></button>}<div className="rf-markdown-history" data-rf-part="markdown-history">{tool(translate(zh, "markdown.undo"),'reeflat-undo',()=>command(undo,true),!checklistEditable.current||history[0]===0)}{tool(translate(zh, "markdown.redo"),'reeflat-redo',()=>command(redo,true),!checklistEditable.current||history[1]===0)}</div>{modeControl}</div>;
  const countControl=full&&<div className="rf-markdown-count" data-rf-part="markdown-count"><span>{Array.from(source).length}{translate(zh, "markdown.characters")}</span>{status}</div>;
  const formatBar=showToolbar&&<div ref={toolbar} className="rf-markdown-toolbar" data-rf-part="markdown-toolbar" role="group" aria-label={translate(zh, "markdown.markdownFormatting")}>
    <div className="rf-markdown-tools">
      {full&&<div className="rf-markdown-tool-group"><button type="button" className="rf-markdown-block-style" title={blockMenu+' · Ctrl+Alt+0–6'} aria-label={blockMenu+'：'+blockLabel} aria-haspopup="menu" aria-expanded={menu?.label===blockMenu} disabled={!canEdit} onMouseDown={event=>event.preventDefault()} onClick={event=>openMenu(event.currentTarget,blockMenu,blockActions)}>{blockLabel}<Icon name="reeflat-chevron-down" size={12}/></button></div>}
      <div className="rf-markdown-tool-group">{tool(translate(zh, "markdown.bold"),'reeflat-bold',()=>command(toggleInline('bold')),!canEdit||formats?.codeBlock,formats?.bold)}{tool(translate(zh, "markdown.italic"),'reeflat-italic',()=>command(toggleInline('italic')),!canEdit||formats?.codeBlock,formats?.italic)}
        {full&&<>{tool(translate(zh, "markdown.strikethrough"),'reeflat-strikethrough',()=>command(toggleInline('strike')),!canEdit||formats?.codeBlock,formats?.strike)}{tool(translate(zh, "markdown.inlineCode"),'reeflat-code',()=>command(toggleInline('code')),!canEdit||formats?.codeBlock,formats?.code)}</>}</div>
      <div className="rf-markdown-tool-group">
        {full&&<><button type="button" title={listMenu} aria-label={listMenu} aria-haspopup="menu" aria-expanded={menu?.label===listMenu} disabled={!canEdit||formats?.codeBlock} onMouseDown={event=>event.preventDefault()} onClick={event=>openMenu(event.currentTarget,listMenu,listActions)}><Icon name={formats?.list==='ordered'?'reeflat-list-ordered':formats?.list==='task'?'reeflat-square-check':'reeflat-list'} size={16}/><Icon name="reeflat-chevron-down" size={10}/></button>{tool(translate(zh, "markdown.quote"),'reeflat-quote',()=>command(toggleQuote),!canEdit||formats?.codeBlock,formats?.quote)}</>}
        {tool(translate(zh, "markdown.link"),'reeflat-link',()=>command(insertLink(false,translate(zh, "markdown.linkText"))),!canEdit||formats?.codeBlock)}
        {full&&<button type="button" title={insertMenu} aria-label={insertMenu} aria-haspopup="menu" aria-expanded={menu?.label===insertMenu} disabled={!canEdit} onMouseDown={event=>event.preventDefault()} onClick={event=>openMenu(event.currentTarget,insertMenu,insertActions)}><Icon name="reeflat-add" size={16}/></button>}
      </div>
      {full&&<><div className="rf-markdown-tool-group"><fieldset className="rf-markdown-extra-tools" disabled={!canEdit}>{tools}</fieldset>{activeTable&&tableCell&&<><button type="button" aria-label={translate(zh, "markdown.tableActions")} title={translate(zh, "markdown.tableActions")} disabled={!canEdit} onMouseDown={event=>event.preventDefault()} onClick={event=>openMenu(event.currentTarget,translate(zh, "markdown.tableActions"),tableActions(tableCell))}><Icon name="reeflat-table" size={16}/></button><DialogTrigger command="table-cell" label={translate(zh, "markdown.editCell")} disabled={!canEdit} content={<label>{translate(zh, "markdown.cellMarkdown")}<input value={cellDraft??activeTable.rows[tableCell.row]?.[tableCell.column]??''} disabled={!canEdit} onCompositionStart={event=>{cellComposing.current=true;compositionActive.current=true;setCellDraft(event.currentTarget.value);composition.current?.(true);}} onCompositionEnd={event=>finishCellComposition(event.currentTarget.value)} onBlur={event=>finishCellComposition(event.currentTarget.value)} onChange={event=>{if(cellComposing.current){setCellDraft(event.target.value);return;}const editor=view.current;if(editor&&editable.current)editTable(tableCell.from,tableCell.row,tableCell.column,'cell',event.target.value)(editor);}}/></label>}><Icon name="reeflat-rename" size={16}/></DialogTrigger></>}</div></>}
    </div>
    {!full&&(modeTarget===undefined?modeControl:modeTarget&&createPortal(modeControl,modeTarget))}
  </div>;
  return <div ref={root} className="rf-markdown-editor" onLoadCapture={event=>{const image=event.target;if(image instanceof HTMLImageElement&&image.naturalWidth&&image.naturalHeight)setImageTarget(old=>old&&old.from===Number(image.dataset.rfImageFrom)&&!old.ratio?{...old,ratio:image.naturalWidth/image.naturalHeight}:old);}} onFocusCapture={syncLiveFocus} onBlurCapture={syncLiveFocus} onClick={openPreviewLink} onAuxClick={openPreviewLink} data-rf-part="markdown-editor" data-profile={profile} data-mode={mode} data-external-controls={modeTarget!==undefined&&outlineTarget!==undefined||undefined} data-external-footer={countTarget!==undefined||undefined} onDoubleClick={event=>{if(!showToolbar)return;if((event.target as Element).closest('[data-rf-table-column]'))root.current?.querySelector<HTMLButtonElement>('[data-rf-command=table-cell]')?.click();}} onContextMenu={event=>{if(!showToolbar)return;if(imageContext(event))return;const cell=(event.target as Element).closest<HTMLElement>('[data-rf-table-column]');if(cell){event.preventDefault();const value={from:Number(cell.dataset.rfTableFrom),row:Number(cell.dataset.rfTableRow),column:Number(cell.dataset.rfTableColumn)};setTableCell(value);openContextMenu({x:event.clientX,y:event.clientY,label:translate(zh, "markdown.tableActions"),actions:tableActions(value),returnFocus:cell});}}}>
    {!full&&formatBar}
    {full&&showToolbar&&(modeTarget===undefined?fullControls:modeTarget&&createPortal(fullControls,modeTarget))}
    <div className="rf-markdown-panes" data-rf-part="markdown-panes">
      {full&&(outlineTarget!==undefined?outlineTarget&&createPortal(outlineContent,outlineTarget):outline&&outlineContent)}
      <div className="rf-markdown-source" ref={mount} hidden={mode==='preview'}/>
      {(mode==='preview'||mode==='split')&&<div className="rf-markdown-preview" ref={preview} data-rf-part="markdown-preview" aria-label={translate(zh, "markdown.markdownPreview")} tabIndex={0}>
        <div className="rf-markdown-preview-content" dangerouslySetInnerHTML={{__html:html}}/>
      </div>}
      {mode==='split'&&<div className="rf-markdown-scrollbar" ref={rail} data-rf-part="markdown-scrollbar" tabIndex={0} aria-label={translate(zh, "markdown.documentScroll")}><div/></div>}
    </div>
    {full&&formatBar}
    {full&&(countTarget===undefined?countControl:countTarget&&createPortal(countControl,countTarget))}
    {full&&showToolbar&&<span hidden><DialogTrigger command="image-size" label={translate(zh, "markdown.resizeImage2")} disabled={!canEdit||!selectedImage} content={<section className="rf-markdown-image-size"><h2>{translate(zh, "markdown.imageSize")}</h2>{(['width','height'] as const).map(dimension=><label key={dimension}>{translate(locale, dimension==='width' ? "markdown.imageWidthPixels" : "markdown.imageHeightPixels")}<input type="number" min={1} max={32768} step={1} disabled={!canEdit||!selectedImage} placeholder={translate(zh, "markdown.auto")} value={selectedImage?.[dimension]??''} onChange={event=>resizeImage(dimension,event.currentTarget.value)}/></label>)}<label><input type="checkbox" checked={imageProportional} disabled={!imageTarget?.ratio} onChange={event=>setImageProportional(event.currentTarget.checked)}/>{translate(zh, "markdown.keepProportions")}</label><button type="button" data-rf-variant="text" disabled={!canEdit||!selectedImage} onClick={()=>{if(imageTarget){setImageTarget(old=>old?{...old,ratio:0}:null);changeImage(imageTarget.from,{width:undefined,height:undefined});}}}>{translate(zh, "markdown.resetSize")}</button></section>}><Icon name="reeflat-image" size={16}/></DialogTrigger></span>}
    {menu&&<ContextMenu menu={menu} onClose={()=>setMenu(null)}/>}
  </div>;
}
