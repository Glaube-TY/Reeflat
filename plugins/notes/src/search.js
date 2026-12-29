import {fileSummaries,filteredFileDisplays,listFiles,readFileConflict,readTextFileChunk,rejectOperation,searchFiles} from '@reeflat/plugin';
import {isReeflatId} from '@reeflat/contracts';
import {parseNotePrefix,utf8Length} from './markdown.ts';
import {titleKey} from './paths.ts';

export const isNoteFile=file=>file.fileExtension==='md'&&file.mime==='text/markdown';
const scans=new Map(),headers=new Map(),positions=new Map();
let sequence=0;

function remember(cache,key,value,limit){
  cache.delete(key);
  cache.set(key,value);
  if(cache.size>limit)cache.delete(cache.keys().next().value);
}

async function readRange(file,offset,seek){
  const chunk=file.selection?await readFileConflict({...file.selection,encoding:'utf8',offset}):
    await readTextFileChunk(file.fileId,{revision:file.revision,offset,maxTextBytes:8192,...(seek?{seek}:{})});
  if(chunk.fileId!==file.fileId||chunk.revision!==file.revision||chunk.versionId!==file.versionId||
     file.contentHash!==undefined&&file.contentHash!==chunk.contentHash||
     (!seek?chunk.offset!==offset:!Number.isSafeInteger(chunk.offset)||chunk.offset<offset||chunk.offset>chunk.size)||typeof chunk.text!=='string')rejectOperation('conflict');
  if(chunk.nextOffset!==null&&(!Number.isSafeInteger(chunk.nextOffset)||chunk.nextOffset<=chunk.offset||chunk.nextOffset>=chunk.size))
    rejectOperation('capability_unavailable');
  return chunk;
}

export async function matchBodyChunk(file,range,needle){
  const chunk=await readRange(file,range.offset);
  return matchText(chunk,range.tail,needle);
}

function matchText(chunk,tail,needle){
  const text=(tail+chunk.text).normalize('NFC');
  const folded=text.toLowerCase();
  const at=folded.indexOf(needle);
  const carry=chunk.nextOffset===null?'':text.match(/(?:[^\p{M}]\p{M}*){0,3}$/u)[0];
  if(at>=0&&at+needle.length<=folded.length-carry.toLowerCase().length){
    const excerpt=text.slice(Math.max(0,at-40),at+needle.length+56).slice(0,512);
    return {snippet:excerpt.replace(/^[\uDC00-\uDFFF]|[\uD800-\uDBFF]$/g,'').replace(/[\s\0]+/g,' ').trim()};
  }
  if(chunk.nextOffset===null)return {};
  const overlap=text.slice(-needle.length-carry.length-40).replace(/^[\uDC00-\uDFFF]/,'');
  return {next:{offset:chunk.nextOffset,tail:overlap}};
}

async function readSearchHeader(scan,file){
  const cached=headers.get(file.versionId);
  if(cached?.fileId===file.fileId&&cached.contentHash===file.contentHash){
    if(scan.entityId&&titleKey(cached.title).includes(scan.titleNeedle))await readRange(file,0);
    return cached;
  }
  const offset=scan.prefix?.offset??0;
  const chunk=await readRange(file,offset);
  const source=(scan.prefix?.text??'')+chunk.text;
  const note=parseNotePrefix(source,chunk.nextOffset===null);
  if(!note){
    scan.prefix={offset:chunk.nextOffset,text:source};
    return;
  }
  if(note.fields.id!==file.fileId)rejectOperation('conflict');
  scan.prefix=undefined;
  const header={fileId:file.fileId,contentHash:file.contentHash,title:note.fields.title,updatedAt:note.fields.updated,
    bodyOffset:utf8Length(source.slice(0,note.bodyStart))};
  const text=source.slice(note.bodyStart);
  if(scan.phase==='title'){
    if(chunk.nextOffset===null&&!titleKey(text).includes(scan.needle))scan.excludedBodies.add(file.fileId);
  }else scan.firstBody={text,nextOffset:chunk.nextOffset};
  remember(headers,file.versionId,header,512);
  return header;
}

function verifyState(scan,state){
  if(!state||scan.state!==undefined&&scan.state!==state)rejectOperation('conflict');
  scan.state=state;
}

async function candidates(scan){
  if(scan.phase==='title'){
    const title=utf8Length(scan.query)<=640?scan.query:'';
    const page=await filteredFileDisplays({pathPrefix:'',fileExtension:'md',limit:5,sortBy:'updated',
      filter:{title,mime:'text/markdown',scanAfter:scan.after??{}}});
    verifyState(scan,page.state);
    scan.files=page.items.map(({fileId,source,updatedAt})=>({fileId,...source,updatedAt}));
    const last=page.items[4];
    scan.after=page.nextAfter??(last?{at:last.updatedAt,fileId:last.fileId}:null);
    return;
  }
  if(scan.phase==='index'){
    try{
      const page=await searchFiles({query:scan.query,limit:5,literal:true,markdown:true,...(scan.after?{cursor:scan.after}:{})});
      const files=page.items.length?await fileSummaries(page.items.map(hit=>hit.fileId)):[];
      scan.files=page.items.map(hit=>files.find(file=>file.fileId===hit.fileId&&file.versionId===hit.versionId))
        .filter(file=>file&&isNoteFile(file));
      scan.after=page.nextCursor;
      return;
    }catch(error){
      if(error?.code!=='plugin_index_not_ready')throw error;
      scan.phase='body';
      scan.after=undefined;
    }
  }
  const page=await listFiles({limit:20,fileExtension:'md',newestUpdated:true,bodyQuery:scan.query,...(scan.after?{cursor:scan.after}:{})});
  verifyState(scan,page.state);
  scan.files=page.items.filter(file=>isNoteFile(file)&&!scan.excludedBodies.has(file.fileId));
  scan.after=page.nextCursor;
}

async function inspectCandidate(scan,items){
  const file=scan.files[0],id=file.fileId,version=file.versionId;
  if(scan.matched.has(id))return true;
  if(!scan.header){
    scan.header=scan.phase==='title'&&file.display&&(file.updatedAt||!titleKey(file.display.title).includes(scan.titleNeedle))
      ?file.display:await readSearchHeader(scan,file);
    if(!scan.header)return false;
  }
  const {title,bodyOffset}=scan.header;
  const key=titleKey(title);
  const item={id,title:title.slice(0,160).replace(/[\uD800-\uDBFF]$/,''),version};
  if(key.includes(scan.titleNeedle)){
    const hit={...item,field:'title'};
    const updated=scan.header.updatedAt??file.updatedAt;
    if(typeof updated==='string'&&Number.isFinite(Date.parse(updated)))hit.snippet=updated.slice(0,10);
    if(scan.entityId||key===scan.titleNeedle)items.push(hit);
    else (key.startsWith(scan.titleNeedle)?scan.starts:scan.contains).push(hit);
    scan.matched.add(id);
    return true;
  }
  if(scan.phase==='title'||bodyOffset>=file.size)return true;
  const positionKey=version+scan.needle;
  const saved=scan.entityId&&!scan.range&&positions.get(positionKey);
  let range=scan.range??{offset:bodyOffset,tail:''};
  let result;
  if(saved?.id===id&&saved.contentHash===file.contentHash){
    const verified=await matchBodyChunk(file,saved.range,scan.needle);
    if(verified.snippet!==undefined){range=saved.range;result=verified;}
  }
  if(!result&&scan.firstBody&&range.offset===bodyOffset&&file.size<=8192)result=matchText(scan.firstBody,'',scan.needle);
  if(!result){
    const seek=range.offset===bodyOffset&&!range.tail&&file.size>8192?scan.query:undefined;
    const chunk=await readRange(file,range.offset,seek);
    if(chunk.offset!==range.offset)range={offset:chunk.offset,tail:''};
    result=matchText(chunk,range.tail,scan.needle);
  }
  scan.firstBody=undefined;
  if(result.next){scan.range=result.next;return false;}
  if(result.snippet!==undefined){
    items.push({...item,field:'body',snippet:result.snippet});
    scan.matched.add(id);
    remember(positions,positionKey,{id,contentHash:file.contentHash,range},128);
  }
  return true;
}

export async function searchNotePage({query,locale='zh',cursor,entityId,limit=5}){
  if(typeof query!=='string'||!query.trim()||query.length>256||!['zh','en'].includes(locale)||
     !Number.isInteger(limit)||limit<1||limit>5||entityId!==undefined&&!isReeflatId(entityId))
    rejectOperation('invalid_argument');
  query=query.trim();
  const items=[];
  let scan;
  if(cursor!==undefined&&!(entityId&&cursor==='resolve')){
    scan=scans.get(cursor);
    if(!scan||scan.query!==query||scan.locale!==locale||scan.limit!==limit||scan.entityId!==entityId)rejectOperation('conflict');
    if(!entityId)verifyState(scan,(await listFiles({fileExtension:'md',limit:1})).state);
    scan={...scan,files:[...scan.files],starts:[...scan.starts],contains:[...scan.contains],
      matched:new Set(scan.matched),excludedBodies:new Set(scan.excludedBodies)};
  }else{
    const needle=titleKey(query);
    scan={query,locale,limit,entityId,titleNeedle:needle,needle,
      phase:entityId?'entity':'title',files:[],starts:[],contains:[],matched:new Set(),excludedBodies:new Set()};
    if(entityId)scan.files=(await fileSummaries([entityId])).filter(file=>file.fileId===entityId&&isNoteFile(file));
  }
  const started=Date.now();
  const readLimit=entityId&&cursor===undefined?2560:8;
  let reads=0,pages=0;
  for(let step=0;step<(entityId?readLimit:40)&&items.length<limit&&reads<readLimit;step++){
    if(!scan.files.length){
      if(entityId)break;
      if(scan.after===null){
        if(scan.phase!=='title'||items.length||scan.starts.length||scan.contains.length)break;
        scan.phase='index';
        scan.after=undefined;
      }
      if(++pages>8)break;
      await candidates(scan);
    }
    if(scan.files.length){
      if(scan.phase!=='title'||!scan.files[0].display)reads++;
      if(await inspectCandidate(scan,items)){
        scan.files.shift();
        scan.header=scan.range=scan.firstBody=undefined;
      }
    }
    if((!entityId||cursor!==undefined)&&Date.now()-started>=80)break;
    if(!entityId&&scan.phase==='body'&&!scan.files.length)break;
  }
  if(entityId){
    if(!scan.files.length)return {items};
    if(cursor===undefined)rejectOperation('capability_unavailable');
  }else{
    if(scan.phase==='title'&&!scan.files.length&&scan.after===null){
      items.push(...scan.starts.splice(0,limit-items.length));
      items.push(...scan.contains.splice(0,limit-items.length));
      if(!scan.starts.length&&!scan.contains.length){
        scan.phase='index';
        scan.after=undefined;
      }
    }
    if(items.length||scan.phase==='index')verifyState(scan,(await listFiles({fileExtension:'md',limit:1})).state);
    if(!scan.files.length&&scan.after===null&&scan.phase!=='title')return {items};
  }
  const preparing=items.length<limit;
  const nextCursor=(preparing?'prepare:':'page:')+(++sequence);
  remember(scans,nextCursor,scan,8);
  return {items,nextCursor,preparing};
}
