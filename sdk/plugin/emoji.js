import {translate} from './ui-text.js';
import {openDialog,notify} from './ui.js';
import {setIcon,listIcons} from './icons.js';
import {isDocumentIcon,isSemanticIcon,documentEmojiPath} from './document-icon.js';
export {isDocumentIcon} from './document-icon.js';
export function setDocumentIcon(element,value=null){
 if(!isDocumentIcon(value))throw Error('invalid_document_icon');
 element.dataset.rfPart='document-icon';element.setAttribute('aria-hidden','true');
 if(value===null||isSemanticIcon(value)){setIcon(element,value??'reeflat-notes');return;}
 const img=element.ownerDocument.createElement('img');img.src=documentEmojiPath(value);img.alt='';img.loading='lazy';img.decoding='async';element.replaceChildren(img);
}
export function bindIconPicker(button,{value=()=>null,onSelect,locale='zh'}){
 let alive=true,opening=false,layer=null,busy=false;const zh=locale==='zh';
 const activate=async()=>{
  if(!alive||button.disabled||opening||layer)return;opening=true;
  try{
   const {default:catalog}=await import('./emoji-catalog.json',{with:{type:'json'}});
   if(!alive||button.disabled)return;
   const doc=button.ownerDocument,root=doc.createElement('div');root.dataset.rfUi='icon-picker';
   const modes=doc.createElement('div');modes.dataset.rfPart='icon-picker-modes';modes.setAttribute('role','group');modes.setAttribute('aria-label',translate(zh, "sdk.iconType"));
   const search=doc.createElement('input');search.type='search';search.placeholder=translate(zh, "sdk.searchEmojiOrIcons");search.setAttribute('aria-label',search.placeholder);
   const group=doc.createElement('select');group.setAttribute('aria-label',translate(zh, "sdk.emojiCategory"));
   const labels=["sdk.emojiCategory.all", "sdk.emojiCategory.smileys", "sdk.emojiCategory.people", "sdk.emojiCategory.components", "sdk.emojiCategory.animals", "sdk.emojiCategory.food", "sdk.emojiCategory.travel", "sdk.emojiCategory.activities", "sdk.emojiCategory.objects", "sdk.emojiCategory.symbols", "sdk.emojiCategory.flags"].map(key=>translate(locale, key));
   labels.forEach((label,index)=>{const option=doc.createElement('option');option.value=index===0?'':String(index-1);option.textContent=label;group.append(option);});
   const grid=doc.createElement('div');grid.dataset.rfPart='icon-picker-grid';grid.setAttribute('role','group');grid.setAttribute('aria-label',translate(zh, "sdk.availableIcons"));
   const footer=doc.createElement('div'),more=doc.createElement('button'),reset=doc.createElement('button'),error=doc.createElement('p');footer.dataset.rfPart='icon-picker-footer';error.setAttribute('role','alert');error.hidden=true;
   for(const control of [more,reset]){control.type='button';control.dataset.rfVariant='text';}
   more.textContent=translate(zh, "sdk.loadMore");reset.textContent=translate(zh, "sdk.useDefault");
   footer.append(more,reset);root.append(modes,search,group,grid,footer,error);
   let mode='emoji',limit=96;const switches=[];
   const choose=async selected=>{if(busy)return;busy=true;root.setAttribute('aria-busy','true');for(const item of root.querySelectorAll('button,input,select'))item.disabled=true;try{if(await onSelect(selected)===false)throw Error('unconfirmed');busy=false;layer?.close('programmatic');}catch{error.textContent=translate(zh, "sdk.changeUnconfirmedCheckTheSaveStatus");error.hidden=false;}finally{busy=false;root.removeAttribute('aria-busy');for(const item of root.querySelectorAll('button,input,select'))item.disabled=false;}};
   const render=()=>{
    if(busy)return;const query=search.value.trim().toLocaleLowerCase(),items=mode==='emoji'?catalog.filter(item=>(!group.value||item.group===Number(group.value))&&(!query||(item.name+' '+item.zh+' '+item.keywords+' '+item.value).toLocaleLowerCase().includes(query))):listIcons(doc).filter(item=>!query||(item.name+' '+item.label.zh+' '+item.label.en).toLocaleLowerCase().includes(query)).map(item=>({value:item.name,name:item.label.en,zh:item.label.zh}));
    grid.replaceChildren();for(const item of items.slice(0,limit)){const entry=doc.createElement('button'),icon=doc.createElement('span');entry.type='button';entry.title=zh?item.zh:item.name;entry.setAttribute('aria-label',entry.title);entry.setAttribute('aria-pressed',String(value()===item.value));setDocumentIcon(icon,item.value);entry.append(icon);entry.addEventListener('click',()=>void choose(item.value));grid.append(entry);}
    if(!items.length){const empty=doc.createElement('p');empty.textContent=translate(zh, "sdk.noMatchingIcons");grid.append(empty);}
    more.hidden=items.length<=limit;group.hidden=mode!=='emoji';for(const [kind,control]of switches)control.setAttribute('aria-pressed',String(kind===mode));
   };
   for(const [kind,label]of [['emoji',translate(zh, "sdk.emoji")],['icons',translate(zh, "sdk.icons")]]){const control=doc.createElement('button');control.type='button';control.textContent=label;control.dataset.rfVariant='text';control.addEventListener('click',()=>{mode=kind;limit=96;render();});modes.append(control);switches.push([kind,control]);}
   search.addEventListener('input',()=>{limit=96;render();});group.addEventListener('change',()=>{limit=96;render();});more.addEventListener('click',()=>{limit+=96;render();});reset.addEventListener('click',()=>void choose(null));render();
   layer=openDialog(root,{position:'anchor',anchor:button,width:'fit-content',label:button.getAttribute('aria-label')??(translate(zh, "sdk.chooseIcon")),initialFocus:'input[type=search]',returnFocus:button,beforeClose:()=>!busy,onClose:()=>{layer=null;}});
  }finally{opening=false;}
 };
 const click=()=>{void activate().catch(()=>notify(translate(zh, "sdk.cannotLoadIconsPleaseTryAgain")));};button.addEventListener('click',click);return()=>{alive=false;button.removeEventListener('click',click);layer?.close('programmatic');};
}
