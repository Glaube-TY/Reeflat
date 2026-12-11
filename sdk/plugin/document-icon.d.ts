export type DocumentIconValue=string|null;
export function isDocumentIcon(value:unknown):value is DocumentIconValue;
export function documentEmojiPath(value:string):string;
export function isSemanticIcon(value:string):boolean;
