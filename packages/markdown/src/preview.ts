import {translate} from '../../i18n/messages.mts';
import MarkdownIt from 'markdown-it';
import footnote from 'markdown-it-footnote';
import hljs from 'highlight.js/lib/common';
import {referenceTitle} from './references.ts';
import {imageSyntax,imageSpans} from './image-format.ts';
import {wikilinks} from './wikilinks.ts';
export const isRelativeLink=(value:string)=>!!value&&value.length<=2048&&!/^(?:[a-z][a-z0-9+.-]*:|[\\/#])/i.test(value)&&!/[\\\u0000-\u0020\u007f]/.test(value);

export const previewLimit = 65536;
export function isWebLink(value:string):boolean {
  if(value.length>2048||!/^https?:\/\/[^/?#@]+(?:[/?#]|$)/i.test(value)||/[\u0000-\u0020\u007f\\]/.test(value))return false;
  try{const url=new URL(value);return (url.protocol==='https:'||url.protocol==='http:')&&!!url.hostname&&!url.username&&!url.password;}catch{return false;}
}
const parser = new MarkdownIt({html:false,linkify:true,maxNesting:32,highlight:(code,language)=>{
  // shortcut: highlight at most 16384 characters per fence; use a worker before raising this limit.
  if(code.length>16384||!language||!hljs.getLanguage(language))return '';
  try{return hljs.highlight(code,{language,ignoreIllegals:true}).value;}catch{return '';}
}}).use(footnote).use(wikilinks).use(imageSyntax);
// External navigation stays in the caller's authorized platform handler; raw HTML remains inert.
parser.renderer.rules.link_open = (tokens,index,options,_env,renderer) => {
  const token=tokens[index],href=String(token.attrGet('href')??'');
  token.attrJoin('class','rf-markdown-link');
  if(!isWebLink(href)&&!href.startsWith('#')&&!isRelativeLink(href)){token.attrs=token.attrs?.filter(([name])=>name!=='href')??null;token.attrSet('aria-disabled','true');}
  if(referenceTitle(String(token.attrGet('title')??''))){token.attrSet('data-rf-reference',token.attrGet('title')!);token.attrs=token.attrs?.filter(([name])=>name!=='title')??null;}
  if(isWebLink(href)){token.attrSet('rel','noopener noreferrer');if(!token.attrGet('title'))token.attrSet('title',href);}
  return renderer.renderToken(tokens,index,options);
};
const renderImage=parser.renderer.rules.image!;
parser.renderer.rules.image = (tokens,index,options,env,renderer) => {
  const token=tokens[index],src=String(token.attrGet('src')??'');
  const attributes=['width','height','style','data-rf-image-from','data-rf-image-to'].flatMap(name=>{const value=token.attrGet(name);return value===null?[]:[' '+name+'="'+parser.utils.escapeHtml(String(value))+'"'];}).join('');
  if(isRelativeLink(src)){
    const alt=renderer.renderInlineAsText(token.children??[],options,env),key=referenceTitle(String(token.attrGet('title')??''));
    return '<img class="rf-markdown-image" tabindex="0" alt="'+parser.utils.escapeHtml(alt)+'" data-rf-image-href="'+parser.utils.escapeHtml(src)+'"'+(key?' data-rf-image-reference="'+parser.utils.escapeHtml(key[0])+'"':'')+attributes+'>';
  }
  if(!isWebLink(src)||!src.toLowerCase().startsWith('https:'))return parser.utils.escapeHtml(renderer.renderInlineAsText(token.children??[],options,env));
  token.attrSet('tabindex','0');token.attrSet('loading','lazy');token.attrSet('decoding','async');token.attrSet('referrerpolicy','no-referrer');token.attrJoin('class','rf-markdown-image');
  return renderImage(tokens,index,options,env,renderer);
};
parser.renderer.rules.table_open=(tokens,index,options,_env,renderer)=>'<div class="rf-markdown-table" tabindex="0">'+renderer.renderToken(tokens,index,options);
parser.renderer.rules.table_close=()=>'</table></div>\n';

export interface ChecklistItem {from:number;textFrom:number;to:number;checked:boolean}
interface PreviewEnv extends Record<PropertyKey,unknown> {tasks:ChecklistItem[];starts:number[];length:number;checklistEditable:boolean;locale:'zh'|'en';docId?:string}
parser.core.ruler.after('inline','rf-task-checkboxes',state => {
  const env=state.env as PreviewEnv,lines=state.src.split('\n');
  for(let i=2;i<state.tokens.length;i++){
    const token=state.tokens[i],text=token.children?.[0];
    if(token.type!=='inline'||state.tokens[i-1].type!=='paragraph_open'||state.tokens[i-2].type!=='list_item_open'||text?.type!=='text'||!token.map)continue;
    const match=/^\[([ xX])\](?:[ \t]+|$)/.exec(text.content);if(!match)continue;
    const raw=lines[token.map[0]]??'',offset=raw.indexOf('['),marker=/^\[([ xX])\](?=[ \t]|$)/.exec(raw.slice(offset));
    if(offset<0||!marker||marker[1]!==match[1]||!/^[ \t>]*(?:(?:[-+*]|\d+[.)])[ \t>]+)*$/.test(raw.slice(0,offset)))continue;
    const from=env.starts[token.map[0]]+offset,checked=match[1]!==' ';
    env.tasks.push({from,textFrom:from+3,to:env.starts[token.map[1]]===undefined?env.length:env.starts[token.map[1]]-1,checked});
    state.tokens[i-2].attrJoin('class','task-list-item');
    const label=token.content.slice(match[0].length).trim().replace(/\s+/g,' ').slice(0,160);
    text.content=text.content.slice(match[0].length);
    const checkbox=new state.Token('html_inline','',0),open=new state.Token('html_inline','',0),close=new state.Token('html_inline','',0);
    checkbox.content='<span data-rf-part="checklist-row"><label data-rf-part="checklist-marker"><input type="checkbox"'+(env.checklistEditable?'':' disabled')+(checked?' checked':'')+' data-rf-task-from="'+from+'" data-rf-task-checked="'+checked+'" aria-label="'+parser.utils.escapeHtml((translate(env.locale, "markdown.task"))+(label?': '+label:''))+'"></label>';
    open.content='<span data-rf-part="checklist-text"'+(checked?' class="rf-markdown-task-completed"':'')+'>';close.content='</span></span>';
    token.children!.unshift(checkbox,open);token.children!.push(close);
  }
});

const renderInline=parser.renderer.renderInline.bind(parser.renderer);
parser.renderer.renderInline=(tokens,options,env)=>{
  const html=renderInline(tokens,options,env),from=tokens[0]?.meta?.rfSourceFrom,to=tokens[0]?.meta?.rfSourceTo;
  return typeof from==='number'&&typeof to==='number'?'<span data-rf-source-from="'+from+'" data-rf-source-to="'+to+'">'+html+'</span>':html;
};

function previewDocument(source:string,docId?:string,checklistEditable=false,locale:'zh'|'en'='en') {
  if(source.length>previewLimit)throw new Error('Preview size exceeded');
  const normalized=source.replace(/\r\n?/g,'\n'),starts=[0];
  for(let i=0;i<normalized.length;i++)if(normalized[i]==='\n')starts.push(i+1);
  if(docId!==undefined&&!/^[a-zA-Z0-9_-]{1,96}$/.test(docId))throw new Error('Invalid preview scope');
  const env:PreviewEnv={...(docId?{docId}:{}),tasks:[],starts,length:normalized.length,checklistEditable,locale},tokens=parser.parse(source,env);
  for(const image of imageSpans(normalized,tokens)){image.token.attrSet('data-rf-image-from',String(image.from));image.token.attrSet('data-rf-image-to',String(image.to));}
  let tableFrom:number|undefined,tableRow=-1,tableColumn=0;
  for(const token of tokens){
    if(token.type==='table_open'&&token.level===0&&token.map){tableFrom=starts[token.map[0]];tableRow=-1;}
    if(tableFrom!==undefined&&token.type==='tr_open'){tableRow++;tableColumn=0;}
    if(tableFrom!==undefined&&['th_open','td_open'].includes(token.type)){token.attrSet('data-rf-table-from',String(tableFrom));token.attrSet('data-rf-table-row',String(tableRow));token.attrSet('data-rf-table-column',String(tableColumn++));token.attrSet('tabindex','0');}
    if(token.type==='table_close')tableFrom=undefined;
    if(token.type==='inline'&&token.map&&token.children?.length&&token.content){
      const start=starts[token.map[0]]??normalized.length,end=starts[token.map[1]]??normalized.length,raw=normalized.slice(start,end);
      const offset=raw.indexOf(token.content);
      if(offset>=0&&!raw.slice(0,offset).trim()&&!raw.slice(offset+token.content.length).trim()){
        const from=start+offset;
        token.children[0].meta={...token.children[0].meta,rfSourceFrom:from,rfSourceTo:from+token.content.length};
      }
    }
    if(!token.map||token.hidden||token.nesting<0||token.type==='inline')continue;
    token.attrSet('data-rf-source-line',String(token.map[0]));
    token.attrSet('data-rf-source-end',String(token.map[1]));
  }
  return {tokens,env,starts,length:normalized.length};
}

export function previewHTML(source:string,docId?:string,checklistEditable=false,locale:'zh'|'en'='en'):string {
  const {tokens,env}=previewDocument(source,docId,checklistEditable,locale);
  return parser.renderer.render(tokens,parser.options,env);
}

export interface PreviewBlock {from:number;to:number;html:string;tasks?:ChecklistItem[]}
export function previewBlocks(source:string,docId:string,checklistEditable=false,locale:'zh'|'en'='en'):PreviewBlock[] {
  const {tokens,env,starts,length}=previewDocument(source,docId,checklistEditable,locale),blocks:PreviewBlock[]=[];
  for(let i=0;i<tokens.length;i++){
    const token=tokens[i],footnote=token.type==='footnote_open';
    if(!footnote&&(token.level!==0||!token.map||token.nesting<0))continue;
    let end=i+1;
    if(footnote){while(end<tokens.length&&tokens[end-1].type!=='footnote_close')end++;}
    else if(token.nesting===1){while(end<tokens.length&&!(tokens[end].level===0&&tokens[end].nesting===-1))end++;end++;}
    const group=tokens.slice(i,end),maps=group.flatMap(item=>item.map?[item.map]:[]);
    if(!maps.length){
      if(footnote){
        const id=token.meta?.id,host=typeof id==='number'?blocks.find(block=>block.html.includes('href="#fn-'+docId+'-'+(id+1)+'"')):undefined;
        if(host)host.html+='<section class="footnotes"><ol class="footnotes-list">'+parser.renderer.render(group,parser.options,env)+'</ol></section>';
      }
      i=end-1;continue;
    }
    const first=Math.min(...maps.map(map=>map[0])),last=Math.max(...maps.map(map=>map[1]));
    const from=starts[first]??length,to=last<starts.length?starts[last]-1:length;
    if(to>from){
      let html=parser.renderer.render(group,parser.options,env);
      if(footnote)html='<section class="footnotes"><ol class="footnotes-list">'+html+'</ol></section>';
      blocks.push({from,to,html,tasks:env.tasks.filter(task=>task.from>=from&&task.from<to)});
    }
    i=end-1;
  }
  blocks.sort((a,b)=>a.from-b.from);
  // Definitions have no visible output, but keep a clickable line so their source remains editable.
  const complete:PreviewBlock[]=[];let at=0;
  for(const block of [...blocks,{from:length,to:length,html:''}]){
    const gap=source.slice(at,block.from),offset=gap.search(/\S/);
    if(offset>=0)complete.push({from:at+offset,to:at+gap.trimEnd().length,html:''});
    if(block.to>block.from)complete.push(block);at=block.to;
  }
  return complete;
}

// Fences use a dedicated renderer that otherwise discards block attributes.
for(const key of ['fence','code_block']){
  const render=parser.renderer.rules[key]!;
  parser.renderer.rules[key]=(tokens,index,options,env,renderer)=>render(tokens,index,options,env,renderer)
    .replace('<pre>','<pre'+renderer.renderAttrs(tokens[index])+'>');
}

export const checklistItems=(source:string):ChecklistItem[]=>source.length<=previewLimit?previewDocument(source).env.tasks:[];

export function checklistChange(source:string,from:number,checked:boolean){
  if(!Number.isSafeInteger(from)||from<0||typeof checked!=='boolean'||source.length>previewLimit)return null;
  const task=checklistItems(source).find(task=>task.from===from);
  return task&&task.checked!==checked?{from:from+1,to:from+2,insert:checked?'x':' '}:null;
}
