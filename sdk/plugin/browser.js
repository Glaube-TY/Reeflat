import {createStorage} from './storage.js';
import {createCollectionStore} from './collection.js';
export {isConflictError,isUnknownOutcomeError,recoverWriteFailure} from './conflict.js';
import {applyIconPack} from './icons.js';
function iconPackState(value){
 if(value===undefined||value===null)return null;
 if(!value||typeof value!=='object'||Array.isArray(value)||Object.keys(value).length!==3||typeof value.key!=='string'||value.key.length>64||!/^([a-z][a-z0-9]*(?:[._-][a-z0-9]+)*)$/.test(value.key)||typeof value.installationId!=='string'||!/^[-0-9a-f]{36}$/.test(value.installationId)||!Number.isSafeInteger(value.revision)||value.revision<0)throw Error('icons_unavailable');
 return Object.freeze({...value});
}

function validViewMount(view){
  if(typeof view.visible!=='boolean'||typeof view.viewKey!=='string'||typeof view.moduleKey!=='string')return false;
  if(view.mount==='desktop')return typeof view.workspaceId==='string'&&typeof view.panelId==='string'&&!Object.hasOwn(view,'cardId');
  if(Object.hasOwn(view,'workspaceId')||Object.hasOwn(view,'panelId'))return false;
  if(view.mount==='mobilePrimary')return !Object.hasOwn(view,'cardId');
  return view.mount==='mobileBento'&&typeof view.cardId==='string'&&/^[a-f0-9]{8}-[a-f0-9]{4}-7[a-f0-9]{3}-[89ab][a-f0-9]{3}-[a-f0-9]{12}$/.test(view.cardId);
}
const themeElements = new WeakMap();
const themeEncoder = new TextEncoder();
function themeEntries(theme) {
  if (!theme || typeof theme !== 'object' || Array.isArray(theme)) throw new Error('theme_unavailable');
  const entries = Object.entries(theme);
  if (entries.length > 512 || entries.some(([name,value]) => name.length > 64 || !/^--rf-[a-z0-9-]+$/.test(name) ||
      typeof value !== 'string' || themeEncoder.encode(value).byteLength > 512) || themeEncoder.encode(JSON.stringify(theme)).byteLength > 12288)
    throw new Error('theme_unavailable');
  const scheme=theme['--rf-color-scheme'];
  if(scheme!==undefined){if(scheme!=='light'&&scheme!=='dark')throw new Error('theme_unavailable');entries.push(['color-scheme',scheme]);}
  return entries;
}

// The native adapter exposes only bounded messages for this live View.
export function connectView() {
  const bridge = globalThis.reeflatView;
  if (!bridge || typeof bridge.send !== 'function' || typeof bridge.subscribe !== 'function')
    throw Object.assign(new Error('view_unavailable'), {code:'view_unavailable'});
  const pending = new Map(), listeners = new Set(), encoder = new TextEncoder();
  let sequence = 0, closed = false, state = null, unsubscribe;
  const fail = (code, unknown = false) => Object.assign(new Error(code),
    {code, ...(unknown ? {outcome:'unknown'} : {})});
  const close = () => {
    if (closed) return;
    closed = true;
    unsubscribe?.();
    globalThis.removeEventListener('pagehide', close);
    for (const entry of pending.values()) {
      clearTimeout(entry.timer); entry.reject(fail('view_unavailable', entry.writes));
    }
    pending.clear(); listeners.clear();
  };
  const receive = text => {
    if (closed || typeof text !== 'string' || text.length > 16384 || encoder.encode(text).byteLength > 16384) return;
    let reply;
    try { reply = JSON.parse(text); } catch { return; }
    if (!reply || typeof reply !== 'object' || Array.isArray(reply)) return;
    if (reply.type === 'view.state') {
      const next = reply.result;
      if (!next || typeof next !== 'object' || !Number.isSafeInteger(next.contentRevision) || next.contentRevision<0 || !Number.isSafeInteger(next.generation) || next.generation < 1 ||
          typeof next.surfaceId !== 'string' || typeof next.sessionId !== 'string' || next.language !== 'zh' && next.language !== 'en') { close(); return; }
      if (next.state !== 'active' || !validViewMount(next) || state && (state.surfaceId !== next.surfaceId ||
          state.sessionId !== next.sessionId || state.generation !== next.generation ||
          state.moduleKey !== next.moduleKey || state.viewKey !== next.viewKey || state.mount !== next.mount ||
          state.cardId !== next.cardId || state.panelId !== next.panelId || state.workspaceId !== next.workspaceId)) { close(); return; }
      let icons;try { themeEntries(next.theme);icons=iconPackState(next.icons); } catch { close(); return; }
      state = Object.freeze({...next,theme:Object.freeze({...next.theme}),icons});
      if(globalThis.document)applyIconPack(icons?{id:JSON.stringify(icons),resolve:name=>new URL('/_reeflat-icons/'+encodeURIComponent(name),globalThis.location.href).href,...(next.iconTransport==='bridge'?{read:readIcon}:{})}:null);
      for (const handler of [...listeners]) {
        try { handler(state); } catch { /* One listener cannot block lifecycle delivery. */ }
      }
      return;
    }
    const entry = pending.get(reply.requestId);
    if (!entry) return;
    pending.delete(reply.requestId); clearTimeout(entry.timer);
    if (typeof reply.error === 'string') entry.reject(fail(reply.error, reply.outcome === 'unknown'));
    else if (Object.hasOwn(reply,'result')) entry.resolve(reply.result);
    else entry.reject(fail('invalid_response',entry.writes));
  };
  const call = (operation, args) => {
    if (closed || sequence >= Number.MAX_SAFE_INTEGER || pending.size >= 8)
      return Promise.reject(fail(closed ? 'view_unavailable' : 'limit_exceeded'));
    const requestId = String(sequence + 1);
    let text;
    try { text = JSON.stringify({requestId,operation,...(args === undefined ? {} : {arguments:args})}); }
    catch { return Promise.reject(fail('invalid_argument')); }
    if (encoder.encode(text).byteLength > 16000) return Promise.reject(fail('payload_too_large'));
    sequence++;
    return new Promise((resolve,reject) => {
      const writes = operation === 'api.invoke' || operation === 'view.menu';
      const timer = operation === 'view.conflicts' ? undefined : setTimeout(() => {
        pending.delete(requestId); reject(fail('timeout',writes));
      },operation === 'view.menu' ? 60000 : 5000);
      pending.set(requestId,{resolve,reject,timer,writes});
      try {
        const rejected = bridge.send(text);
        if (typeof rejected === 'string') {
          pending.delete(requestId);clearTimeout(timer);sequence--;reject(fail(rejected));
        }
      }
      catch { pending.delete(requestId);clearTimeout(timer);reject(fail('view_unavailable',writes)); }
    });
  };
  const readIcon=async name=>{
    let offset=0,total=-1,mime='';const chunks=[];
    for(let frame=0;frame<129;frame++){
      const value=await call('view.icon',{name,offset});
      if(!value||!['image/svg+xml','image/png','image/jpeg','image/webp'].includes(value.mime)||typeof value.base64!=='string'||value.base64.length>10924||value.offset!==offset||!Number.isSafeInteger(value.totalBytes)||value.totalBytes<0||value.totalBytes>1048576||total>=0&&total!==value.totalBytes||mime&&mime!==value.mime)throw fail('invalid_response');
      const bytes=Uint8Array.from(atob(value.base64),char=>char.charCodeAt(0));if(bytes.length>8192)throw fail('invalid_response');chunks.push(bytes);offset+=bytes.length;total=value.totalBytes;mime=value.mime;
      if(value.nextOffset===null){if(offset!==total)throw fail('invalid_response');return new Response(new Blob(chunks,{type:mime}),{headers:{'Content-Type':mime}});}
      if(!bytes.length||value.nextOffset!==offset)throw fail('invalid_response');
    }
    throw fail('body_too_large');
  };
  unsubscribe = bridge.subscribe(receive);
  globalThis.addEventListener('pagehide',close,{once:true});
  const invoke=(operationId,input)=>call('api.invoke',{operationId,input});
  const allocate=()=>invoke('identity.allocate',null);
  return Object.freeze({
    ...createStorage(invoke,allocate),
    readRecordBasis:(typeKey,entityId)=>invoke('data.get',{typeKey,entityId,withHeads:true}),
    patchRecord:(typeKey,entityId,options)=>invoke('data.patch',{...options,typeKey,entityId}),
    writeAttachmentChunk:request=>invoke('data.attachment.write',request),
    readAttachmentChunk:request=>invoke('data.attachment.read',request),
    openCollection:createCollectionStore(invoke,allocate),
    openConflictResolver:(options={})=>call('view.conflicts',options),
    listFileConflicts:(options={})=>invoke('files.conflicts.list',options),
    systemStatus:()=>call('api.invoke',{operationId:'system.status',input:{}}),
    getEnvironment:()=>call('api.invoke',{operationId:'system.environment',input:{}}),
    openLink: uri => call('api.invoke',{operationId:'system.links.open',input:{uri}}),
    describe: () => call('view.describe'),
    openContextMenu: options => call('view.menu',options),
    notifications: Object.freeze({show: async (message,options={})=>{
      const key=options.key??('notice.'+(sequence+1));
      await call('view.notification',{...options,action:'show',key,message});
      return Object.freeze({update:(text,changes={})=>call('view.notification',{...changes,action:'update',key,message:text}),close:()=>call('view.notification',{action:'close',key})});
    }}),
    discover: () => call('api.discover'),
    invoke,
    onState(handler) {
      if (closed || typeof handler !== 'function' || listeners.size >= 16) throw fail('view_unavailable');
      listeners.add(handler); if (state) handler(state);
      return () => listeners.delete(handler);
    },
    close,
  });
}

// Opt-in variables only: no stylesheet injection, selectors or plugin layout changes.
export function applyTheme(theme, element = globalThis.document?.documentElement) {
  const style = element?.style;
  if (!style || ['getPropertyValue','getPropertyPriority','setProperty','removeProperty'].some(name => typeof style[name] !== 'function')) throw new Error('theme_unavailable');
  const entries = themeEntries(theme), previous = themeElements.get(element) ?? new Map(), next = new Map();
  const unchanged = (name,saved) => style.getPropertyValue(name) === saved.applied && style.getPropertyPriority(name) === saved.appliedPriority;
  const names = new Set(entries.map(([name]) => name));
  for (const [name,saved] of previous) {
    if (names.has(name) || !unchanged(name,saved)) continue;
    if (saved.original) style.setProperty(name,saved.original,saved.priority); else style.removeProperty(name);
  }
  for (const [name,value] of entries) {
    const saved = previous.get(name);
    const original = saved && unchanged(name,saved) ? saved : {original:style.getPropertyValue(name),priority:style.getPropertyPriority(name)};
    style.setProperty(name,value);
    next.set(name,{...original,applied:style.getPropertyValue(name),appliedPriority:style.getPropertyPriority(name)});
  }
  themeElements.set(element,next);
}
