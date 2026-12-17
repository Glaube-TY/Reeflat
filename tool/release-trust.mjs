import {readFileSync} from 'node:fs';
export const windowsTrust=JSON.parse(readFileSync(new URL('./windows-update-keys.json',import.meta.url),'utf8'));
const id=s=>typeof s==='string'&&/^[A-Za-z0-9@+._:-]{1,128}$/.test(s);
export function selectUpdateKey(ring,requested){
 const wanted=requested===undefined?ring.legacyKeyId:requested;
 if(!id(wanted)||!id(ring.legacyKeyId)||!Number.isInteger(ring.minGeneration)||ring.minGeneration<1||ring.minGeneration>2147483647||
    !Array.isArray(ring.keys)||ring.keys.length<1||ring.keys.length>32)throw Error('Invalid trusted update key policy');
 const ids=new Set(),materials=new Set();let selected;
 for(const k of ring.keys){
  if(!k||Object.keys(k).length!==6||k.purpose!=='windows-update'||k.algorithm!=='minisign'||!id(k.keyId)||ids.has(k.keyId)||
     !Number.isInteger(k.generation)||k.generation<1||k.generation>2147483647||!['active','revoked'].includes(k.status)||
     typeof k.publicKey!=='string'||k.publicKey.length>2048)throw Error('Invalid trusted update key');
  const text=Buffer.from(k.publicKey,'base64');
  const parts=text.toString('utf8').trimEnd().split(/\r?\n/);const packet=Buffer.from(parts[1]??'','base64');
  if(text.toString('base64')!==k.publicKey||parts.length!==2||!parts[0].startsWith('untrusted comment:')||packet.length!==42||packet.subarray(0,2).toString()!=='Ed'||packet.toString('base64')!==parts[1]||materials.has(parts[1]))throw Error('Invalid or duplicate Minisign key');
  ids.add(k.keyId);materials.add(parts[1]);if(k.keyId===wanted&&k.status==='active'&&k.generation>=ring.minGeneration)selected=k;
 }
 if(!selected)throw Error('Unknown, revoked or obsolete update key');return selected;
}
