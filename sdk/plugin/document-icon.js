import {emojiKeys} from './emoji-values.js';
import {emojiKey,emojiShard} from './emoji-id.js';
import {isIconName} from './icons.js';
const emojis=new Set(emojiKeys);
export function isDocumentIcon(value){return value===null||typeof value==='string'&&value.length<=64&&(isIconName(value)||emojis.has(emojiKey(value)));}
export function documentEmojiPath(value){const key=emojiKey(value);if(!emojis.has(key))throw Error('invalid_document_icon');return '/_reeflat-emoji/'+emojiShard(key)+'/'+key+'.webp';}
export function isSemanticIcon(value){return isIconName(value);}
