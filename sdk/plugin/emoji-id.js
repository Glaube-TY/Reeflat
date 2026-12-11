export function emojiKey(value){return typeof value==='string'?[...value].filter(c=>c!=='\uFE0F').map(c=>c.codePointAt(0).toString(16)).join('-'):'';}
export function emojiShard(key){let hash=2166136261;for(const c of key)hash=Math.imul(hash^c.charCodeAt(0),16777619);return (hash>>>0).toString(16).padStart(8,'0').slice(0,2);}
