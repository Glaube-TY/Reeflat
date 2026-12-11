import type {DocumentIconValue} from './document-icon.js';
export {isDocumentIcon} from './document-icon.js';
export function setDocumentIcon(element:HTMLElement,value?:DocumentIconValue):void;
export function bindIconPicker(button:HTMLButtonElement,options:{value?:()=>DocumentIconValue;onSelect:(value:DocumentIconValue)=>boolean|void|Promise<boolean|void>;locale?:'zh'|'en'}):()=>void;
