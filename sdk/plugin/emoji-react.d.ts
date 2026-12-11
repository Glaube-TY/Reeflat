import type {ReactElement} from 'react';
import type {DocumentIconValue} from './document-icon.js';
export function DocumentIcon(props:{value?:DocumentIconValue}):ReactElement;
export function DocumentIconPicker(props:{value?:DocumentIconValue;label:string;locale?:'zh'|'en';disabled?:boolean;onSelect:(value:DocumentIconValue)=>boolean|void|Promise<boolean|void>}):ReactElement;
