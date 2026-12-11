import {resolveLanguage, languages, translate} from '../../../../packages/i18n/messages.mts';

const form=document.getElementById('authorize'),field=document.getElementById('token'),message=document.getElementById('message'),button=form.querySelector('button');
const options=new URLSearchParams(location.search);
const requested=options.get('lang');
const embedded=window.parent!==window&&options.get('mode')==='hub';
let hubPort;
if(embedded){
 button.disabled=true;
 const connect=event=>{
  if(event.source!==window.parent||event.origin!==new URL(location.href).origin||event.data!=='reeflat-hub-document'||event.ports.length!==1)return;
  window.removeEventListener('message',connect);
  hubPort=event.ports[0];button.disabled=false;
 };
 window.addEventListener('message',connect);
 window.addEventListener('keydown',event=>{if(event.key==='Escape'&&!event.repeat){event.preventDefault();hubPort?.postMessage({action:'escape'});}});
}
async function readSpecification(token){
 if(!embedded){
  const response=await fetch('/api/openapi.json',{headers:{Authorization:'Bearer '+token},cache:'no-store'});
  if(!response.ok)throw Error('unauthorized');
  return response.json();
 }
 if(!hubPort)throw Error('unavailable');
 return new Promise((resolve,reject)=>{
  const timeout=setTimeout(()=>{hubPort.onmessage=null;reject(Error('unavailable'));},21000);
  hubPort.onmessage=event=>{clearTimeout(timeout);hubPort.onmessage=null;if(event.data?.spec)resolve(event.data.spec);else reject(Error('unauthorized'));};
  hubPort.postMessage({action:'read',token});
 });
}
let saved;
try{saved=localStorage.getItem('reeflat.language');}catch{}
const language=resolveLanguage(requested??saved??navigator.language);
document.documentElement.lang=languages[language];
form.querySelector('label').textContent=translate(language, 'apiDocs.accessToken');
button.textContent=translate(language, 'apiDocs.open');
message.textContent=translate(language, 'apiDocs.tokenLocation');
form.addEventListener('submit',async event=>{
 event.preventDefault();const token=field.value;button.disabled=true;message.textContent=translate(language, 'apiDocs.loading');
 try{const spec=await readSpecification(token);
  const ui=SwaggerUIBundle({spec,dom_id:'#docs',persistAuthorization:false,tryItOutEnabled:false,...(embedded?{supportedSubmitMethods:[]}:{}),filter:true,displayRequestDuration:true,validatorUrl:null,queryConfigEnabled:false,requestInterceptor:request=>{if(embedded||new URL(request.url,location.origin).origin!==location.origin)throw Error('external_request_forbidden');request.headers.Authorization='Bearer '+token;return request;}});
  if(!embedded)ui.preauthorizeApiKey('bearerAuth',token);field.value='';form.hidden=true;
 }catch{message.textContent=translate(language, 'apiDocs.loadFailed');}finally{button.disabled=false;}
});
