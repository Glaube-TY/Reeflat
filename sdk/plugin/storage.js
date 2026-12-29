export function createStorage(call,allocate) {
 const known=new Map(),pending=new Map(),alphabet='ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/';
 const isAbsolute=path=>/^(?:[a-z]:[\\/]|\/|\\\\)/i.test(path);
 const bytes=text=>{let size=0;for(const character of text){const point=character.codePointAt(0);if(point>=0xd800&&point<=0xdfff)throw Error('invalid_utf8');size+=point<128?1:point<2048?2:point<65536?3:4;}return size;};
 const joinBase64=parts=>{
  const result=[];let acc=0,bits=0;
  for(const part of parts){let value=0,count=0;const length=part.length/4*3-(part.endsWith('==')?2:part.endsWith('=')?1:0);let consumed=0;
   for(const char of part){if(char==='=')break;value=(value<<6)|alphabet.indexOf(char);count+=6;if(count<8)continue;count-=8;const byte=(value>>count)&255;if(consumed++>=length)break;acc=(acc<<8)|byte;bits+=8;while(bits>=6){bits-=6;result.push(alphabet[(acc>>bits)&63]);}}
  }
  if(bits)result.push(alphabet[(acc<<(6-bits))&63]);while(result.length%4)result.push('=');return result.join('');
 };
 const scopeKey=(path,scope)=>`${scope??'auto'}:${path}`;
 const lookup=async(path='data.json',options={})=>{
  const blocked=pending.get(scopeKey(path,options.scope));if(blocked)throw Object.assign(Error('unknown'),{code:'unknown',...blocked});
  const scope=options.scope??'shared';let value,actual=scope;
  if(scope==='shared'){
   try{value=await call('files.lookup',{path});}
   catch(error){if(options.scope||!isAbsolute(path)||!['invalid_argument','forbidden'].includes(error.code))throw error;actual='external';}
  }
  if(actual!=='shared'){
   if(!['device','external'].includes(actual))throw Error('invalid_argument');
   const part=await call('files.scoped.read',{path,scope:actual,encoding:'base64'});
   value=part?{path,scope:actual,readProof:part.readProof,contentHash:part.contentHash,size:part.size,deleted:false}:null;
  }
  known.set(scopeKey(path,options.scope),{value,scope:actual});return value;
 };
 const remembered=async(path,options)=>{const key=scopeKey(path,options.scope);const blocked=pending.get(key);if(blocked)throw Object.assign(Error('unknown'),{code:'unknown',...blocked});if(!known.has(key))await lookup(path,options);return known.get(key);};
 const loadData=async(path='data.json',options={})=>{
  const file=await lookup(path,options);if(!file||file.deleted)return null;
  const {scope}=known.get(scopeKey(path,options.scope)),format=options.format??'json',parts=[];let offset=0;
  for(;;){const part=scope==='shared'?await call('files.read.chunk',{fileId:file.fileId,revision:file.revision,encoding:format==='base64'?'base64':'utf8',offset}):await call('files.scoped.read',{path,scope,expectedHash:file.contentHash,readProof:file.readProof,encoding:format==='base64'?'base64':'utf8',offset});if(!part)throw Error('external_change');parts.push(format==='base64'?part.contentBase64:part.text);if(part.nextOffset===null||part.nextOffset===undefined)break;if(part.nextOffset<=offset)throw Error('invalid_response');offset=part.nextOffset;}
  const text=format==='base64'?joinBase64(parts):parts.join('');return format==='json'?JSON.parse(text.charCodeAt(0)===0xfeff?text.slice(1):text):text;
 };
 async function saveData(path,data,options={}){
  if(arguments.length===1||typeof path!=='string'){options=data??{};data=path;path='data.json';}
  const format=options.format??'json',content=format==='json'?JSON.stringify(data):data;
  if(typeof content!=='string'||!['json','text','base64'].includes(format))throw Error('invalid_argument');const base64=format==='base64';
  if(base64&&!/^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$/.test(content))throw Error('invalid_base64');
  const total=base64?content.length/4*3-(content.endsWith('==')?2:content.endsWith('=')?1:0):bytes(content);
  const previous=await remembered(path,options),scope=previous.scope,fileId=scope==='shared'?(options.fileId??previous.value?.fileId??await allocate()):undefined,requestId=options.requestId??await allocate();
  if(scope==='shared'&&total>1048576)throw Object.assign(Error('body_too_large'),{code:'body_too_large'});
  const extension=path.split(/[\\/]/).pop().includes('.')?path.split('.').pop().toLowerCase():'';
  const input=scope==='shared'?{fileId,requestId,expectedRevision:options.expectedRevision??previous.value?.revision??0,path,fileExtension:extension}:{path,scope,requestId,expectedHash:options.expectedHash===undefined?previous.value?.contentHash??null:options.expectedHash,totalBytes:total};
  const prefix=scope==='shared'?'files.upload.':'files.scoped.';
  try{
   let result;
   if(scope==='shared'&&total<=2048)result=await call('files.write',{...input,[base64?'contentBase64':'text']:content});
   else{
    let upload=await call(prefix+'begin',scope==='shared'?{...input,totalBytes:total}:input);
    if(upload?.status==='superseded'||upload?.status==='rejected')throw Object.assign(Error('conflict'),{code:'conflict'});
    if(!upload||upload.receivedBytes!==0)throw Object.assign(Error('unknown'),{code:'unknown'});
    for(let at=0;at<content.length;){
     let end=Math.min(content.length,at+(base64?8192:2048));
     if(!base64&&end<content.length&&content.charCodeAt(end)>=0xdc00&&content.charCodeAt(end)<=0xdfff)end--;
     upload=await call(prefix+'append',{requestId,revision:upload.revision,offset:upload.receivedBytes,[base64?'contentBase64':'text']:content.slice(at,end)});
     at=end;
    }
    result=await call(prefix+'commit',{requestId,revision:upload.revision});
   }
   if(result?.status==='superseded'||result?.status==='rejected')throw Object.assign(Error('conflict'),{code:'conflict'});
   if(result?.status!=='committed')throw Object.assign(Error('unknown'),{code:'unknown'});
   known.set(scopeKey(path,options.scope),{scope,value:{fileId,revision:result.revision,contentHash:result.contentHash,path,deleted:false}});
   if(scope!=='shared')await call('files.scoped.forget',{requestId}).catch(()=>{});
   return result;
  }catch(error){if(error&&typeof error==='object'){if(error.code==='conflict')known.delete(scopeKey(path,options.scope));Object.assign(error,{requestId,...(fileId?{fileId}:{}),scope});if(['unknown','plugin_outcome_unknown','view_unavailable','capability_unavailable'].includes(error.code))pending.set(scopeKey(path,options.scope),{requestId,fileId,scope});}throw error;}
 };
 const removeData=async(path='data.json',options={})=>{
  const previous=await remembered(path,options);if(!previous.value||previous.value.deleted)return null;
  const {scope,value}=previous,requestId=options.requestId??await allocate();
  try{let result;if(scope==='shared')result=await call('files.delete',{fileId:value.fileId,requestId,expectedRevision:options.expectedRevision??value.revision});else{const upload=await call('files.scoped.begin',{path,scope,requestId,expectedHash:value.contentHash,totalBytes:0,delete:true});result=await call('files.scoped.commit',{requestId,revision:upload.revision});}known.set(scopeKey(path,options.scope),{scope,value:scope==='shared'?{...value,...result,deleted:true}:null});return result;}
  catch(error){if(error&&typeof error==='object'){if(error.code==='conflict')known.delete(scopeKey(path,options.scope));Object.assign(error,{requestId,scope});if(['unknown','plugin_outcome_unknown','view_unavailable','capability_unavailable'].includes(error.code))pending.set(scopeKey(path,options.scope),{requestId,scope});}throw error;}
 };
 const dataWriteOutcome=async(requestId,{scope='shared'}={})=>{const result=await call(scope==='shared'?'files.outcome':'files.scoped.outcome',{requestId});if(result?.status==='committed'||result?.status==='rejected'||result?.status==='superseded')for(const [key,value]of pending)if(value.requestId===requestId){pending.delete(key);known.delete(key);}return result;};
 return Object.freeze({lookupData:lookup,loadData,saveData,removeData,dataWriteOutcome,listFileGrants:(page={})=>call('files.grants.list',page),pendingScopedData:()=>call('files.scoped.pending',{}),forgetScopedData:requestId=>call('files.scoped.forget',{requestId}),cancelScopedData:requestId=>call('files.scoped.cancel',{requestId}),reconcileScopedData:async requestId=>{await call('files.scoped.reconcile',{requestId});return dataWriteOutcome(requestId,{scope:'device'});}});
}
