import {defaultIcons,defaultIconPack} from './icons.generated.js';
export {defaultIconPack};
const namespace='http://www.w3.org/2000/svg';
const registryKey=Symbol.for('reeflat.icons.v1');
export const iconNames=Object.freeze(Object.keys(defaultIcons));
export function isIconName(name){return typeof name==='string'&&name.length<=64&&/^[a-z][a-z0-9]*(?:[._-][a-z0-9]+)*$/.test(name);}
export function listIcons(doc=globalThis.document){
 const names=doc?.[registryKey]?.pack?.names;
 if(!names?.length)return defaultIconPack.icons;
 const extra=[...new Set(names)].filter(name=>isIconName(name)&&!Object.hasOwn(defaultIcons,name)).sort();
 return [...defaultIconPack.icons,...extra.map(name=>({name,label:{zh:name,en:name},source:'icon-pack'}))];
}
function registry(doc){let value=doc[registryKey];if(!value){value={pack:null,refs:new Set(),sources:new Map(),images:new Map(),bindings:new WeakMap(),loading:Promise.resolve()};Object.defineProperty(doc,registryKey,{value});}return value;}
function source(doc,name){
 const state=registry(doc),key=Object.hasOwn(defaultIcons,name)?name:'reeflat-help';
 if(!state.sources.has(key)){
  const Parser=doc.defaultView?.DOMParser??globalThis.DOMParser;
  const svg=new Parser().parseFromString(defaultIcons[key],'image/svg+xml').documentElement;
  if(svg.localName!=='svg'||svg.namespaceURI!==namespace)throw Error('icon_unavailable');
  state.sources.set(key,svg);
 }
 return state.sources.get(key);
}
function draw(svg,binding){
 const {name,options}=binding,doc=svg.ownerDocument,state=registry(doc),fallback=source(doc,name);
 svg.style.removeProperty('mask-image');svg.style.removeProperty('-webkit-mask-image');
 svg.replaceChildren(...Array.from(fallback.children,child=>doc.importNode(child,true)));
 for(const attribute of ['viewBox','fill','stroke','stroke-width','stroke-linecap','stroke-linejoin']){
  const value=fallback.getAttribute(attribute);if(value===null)svg.removeAttribute(attribute);else svg.setAttribute(attribute,value);
 }
 svg.style.strokeWidth='var(--rf-icon-stroke-width, 1.25)';
 const pack=options.defaultOnly?null:state.pack,url=pack?.resolve(name);
 if(typeof url!=='string'||!url)return;
 let image=state.images.get(url);
 if(!image){
  image={status:'loading',nodes:new Set(),source:'',mime:''};state.images.set(url,image);
  const ImageClass=doc.defaultView?.Image??globalThis.Image,picture=new ImageClass(),controller=new AbortController();
  const settle=status=>{image.status=status;picture.onload=null;picture.onerror=null;clearTimeout(timer);picture.removeAttribute('src');for(const node of image.nodes){const current=registry(node.ownerDocument).bindings.get(node);if(current&&registry(node.ownerDocument).pack===pack)draw(node,current);}image.nodes.clear();};
  let timer;
  picture.onload=()=>settle('ready');picture.onerror=()=>settle('failed');
  // Keep one resource read in flight per Document; the shared native broker also serves edits and lifecycle messages.
  const load=state.loading.then(async()=>{
   if(state.pack!==pack)return;
   timer=setTimeout(()=>{controller.abort();settle('failed');},10000);
   const inline=/^data:(image\/(?:svg\+xml|png|jpeg|webp));base64,([A-Za-z0-9+/]*={0,2})$/.exec(url);
   const response=pack.read?await pack.read(name):inline&&url.length<=1398200?new Response(Uint8Array.from(atob(inline[2]),char=>char.charCodeAt(0)),{headers:{'Content-Type':inline[1]}}):await (doc.defaultView?.fetch??globalThis.fetch)(url,{signal:controller.signal});if(!response.ok)throw Error('icon_unavailable');
   const mime=response.headers.get('content-type')?.split(';')[0].trim();if(!['image/svg+xml','image/png','image/jpeg','image/webp'].includes(mime))throw Error('icon_unavailable');
   const bytes=await response.arrayBuffer();if(bytes.byteLength>1024*1024||controller.signal.aborted)throw Error('icon_unavailable');
   const Reader=doc.defaultView?.FileReader??globalThis.FileReader;image.mime=mime;
   image.source=await new Promise((resolve,reject)=>{const reader=new Reader();reader.onload=()=>resolve(reader.result);reader.onerror=()=>reject(Error('icon_unavailable'));reader.readAsDataURL(new (doc.defaultView?.Blob??globalThis.Blob)([bytes],{type:mime}));});
   if(controller.signal.aborted)return;picture.src=image.source;
  });
  state.loading=load.catch(()=>{if(image.status==='loading')settle('failed');});
 }
 if(image.status==='loading'){image.nodes.add(svg);return;}
 if(image.status!=='ready')return;
 svg.setAttribute('viewBox','0 0 24 24');svg.setAttribute('fill','currentColor');svg.setAttribute('stroke','none');
 // Untrusted packs stay in the browser's inert image renderer; their SVG is never inserted into the DOM.
 const resource=doc.createElementNS(namespace,'image');resource.setAttribute('href',image.source);resource.setAttribute('width','24');resource.setAttribute('height','24');
 if(image.mime==='image/svg+xml'){
  const rect=doc.createElementNS(namespace,'rect');rect.setAttribute('width','24');rect.setAttribute('height','24');svg.replaceChildren(rect);
  const mask='url('+JSON.stringify(image.source)+')';svg.style.maskImage=mask;svg.style.webkitMaskImage=mask;svg.style.maskSize='100% 100%';svg.style.maskRepeat='no-repeat';svg.style.maskMode='alpha';
 }else svg.replaceChildren(resource);
}
export function createIcon(name,options={}){
 if(!isIconName(name))throw Error('invalid_icon_name');
 if(options.size!==undefined&&(!Number.isFinite(options.size)||options.size<=0||options.size>1024))throw Error('invalid_icon_size');
 const doc=options.document??globalThis.document,svg=doc.createElementNS(namespace,'svg');
 svg.dataset.rfIcon=name;svg.setAttribute('focusable','false');svg.setAttribute('width',String(options.size??18));svg.setAttribute('height',String(options.size??18));
 svg.setAttribute('aria-hidden',options.label?'false':'true');if(options.label){svg.setAttribute('role','img');svg.setAttribute('aria-label',options.label);}
 svg.style.width=options.size===undefined?'var(--rf-icon-size, 18px)':options.size+'px';svg.style.height=svg.style.width;svg.style.flexShrink='0';svg.style.pointerEvents='none';svg.style.color='var(--rf-icon-color, inherit)';svg.style.verticalAlign='middle';
 const binding={name,options},state=registry(doc);state.bindings.set(svg,binding);state.refs.add(new WeakRef(svg));draw(svg,binding);return svg;
}
export function setIcon(element,name,options={}){const svg=createIcon(name,{...options,document:element.ownerDocument});element.replaceChildren(svg);return svg;}
/** @internal Host/bridge integration. The resolver must return only host-authorized local resources. */
export function applyIconPack(pack,doc=globalThis.document){
 const state=registry(doc);if(state.pack?.id===pack?.id)return;
 state.pack=pack;state.images.clear();
 for(const ref of state.refs){const svg=ref.deref();if(!svg){state.refs.delete(ref);continue;}const binding=state.bindings.get(svg);if(binding)draw(svg,binding);}
}
