import {createHash} from 'node:crypto';

export function httpFailure(label,response){
 const retryAfter=response.headers.get('retry-after');
 const delay=retryAfter&&(/^\d+$/.test(retryAfter)?Number(retryAfter)*1000:Date.parse(retryAfter)-Date.now());
 return Object.assign(Error(label+': HTTP '+response.status),{status:response.status,retryAfter:delay});
}

function transient(error){
 return error.status===408||error.status===429||error.status>=500&&error.status<=599||
  /^(ECONNRESET|ECONNABORTED|ETIMEDOUT|EPIPE|EAI_AGAIN|UND_ERR_SOCKET|UND_ERR_\w+_TIMEOUT)$/.test(error.code??error.cause?.code)||
  error.name==='TimeoutError'||error.cause?.name==='TimeoutError'||/timeout|timed out|connection reset|unexpected EOF|HTTP (408|429|5\d\d)\b/i.test(error.message);
}

export async function retryRead(label,read,delays=[1000,2000,4000,8000,15000]){
 for(let attempt=0;;attempt++){
  let delay=delays[attempt];
  try{
   const value=await read();
   if(value!==undefined)return value;
  }catch(error){
   if(delay===undefined||!transient(error)||error.retryAfter>30000)throw error;
   delay=Math.max(delay,error.retryAfter||0);
  }
  if(delay===undefined)throw Error('Timed out confirming '+label);
  console.warn('Retrying read: '+label+' in '+delay+' ms');
  await new Promise(resolve=>setTimeout(resolve,delay));
 }
}

export function releaseJournal(plan,save){
 const {tag,channel,revision,title,notesHash,androidVersionCode,previousChannel,assets,keep}=plan;
 const fingerprint=createHash('sha256').update(JSON.stringify({tag,channel,revision,title,notesHash,androidVersionCode,previousChannel,assets,keep})).digest('hex');
 const intents=plan.intents??=[];
 if(intents.some(entry=>entry.fingerprint!==fingerprint))throw Error('Release intent differs from the approved plan');
 return async (operation,expected,write,confirm)=>{
  let intent=intents.find(entry=>entry.operation===operation);
  if(!intent){
   intent={operation,fingerprint,tag,revision,expected,requestedAt:new Date().toISOString()};
   intents.push(intent);
   await save();
   try{
    await write();
   }catch(error){
    if(!transient(error)&&!error.unknown)throw error;
    console.warn('Unknown write result, checking '+operation);
   }
  }
  const result=await confirm();
  if(!intent.confirmedAt){
   intent.confirmedAt=new Date().toISOString();
   await save();
  }
  return result;
 };
}
