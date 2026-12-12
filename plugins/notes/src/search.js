import {fileSummaries,filteredFileDisplays,listFiles,readTextFileChunk,rejectOperation,searchFiles} from '@reeflat/plugin';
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

async function readRange(file,offset){
  const chunk=await readTextFileChunk(file.fileId,{revision:file.revision,offset,maxTextBytes:8192});
  if(chunk.fileId!==file.fileId||chunk.revision!==file.revision||chunk.versionId!==file.versionId||
     file.contentHash!==undefined&&file.contentHash!==chunk.contentHash||
     chunk.offset!==offset||typeof chunk.text!=='string')rejectOperation('conflict');
  if(chunk.nextOffset!==null&&(!Number.isSafeInteger(chunk.nextOffset)||chunk.nextOffset<=offset||chunk.nextOffset>=chunk.size))
    rejectOperation('capability_unavailable');
  return chunk;
}

export async function matchBodyChunk(file,range,needle){
  const chunk=await readRange(file,range.offset);
  return matchText(chunk,range.tail,needle);
}

function matchText(chunk,tail,needle){
  const text=tail+chunk.text;
  const at=text.toLowerCase().indexOf(needle);
  if(at>=0){
    const excerpt=text.slice(Math.max(0,at-40),at+needle.length+56).slice(0,512);
    return {snippet:excerpt.replace(/^[\uDC00-\uDFFF]|[\uD800-\uDBFF]$/g,'').replace(/[\s\0]+/g,' ').trim()};
  }
  if(chunk.nextOffset===null)return {};
  return {next:{offset:chunk.nextOffset,tail:text.slice(-needle.length)}};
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
    if(chunk.nextOffset===null&&!text.toLowerCase().includes(scan.needle))scan.excludedBodies.add(file.fileId);
  }else scan.firstBody={text,nextOffset:chunk.nextOffset};
  remember(headers,file.versionId,header,512);
  return header;
}

function verifyState(scan,state){
  if(!state||scan.state!==undefined&&scan.state!==state)rejectOperation('conflict');
  scan.state=state;
}

async function candidates(scan){
  if(scan.phase==='title'&&scan.filtered){
    const page=await filteredFileDisplays({pathPrefix:'docs',fileExtension:'md',limit:5,sortBy:'updated',
      filter:{title:scan.query,mime:'text/markdown',scanAfter:scan.after??{}}});
    verifyState(scan,page.state);
    scan.files=page.items.map(({fileId,source,updatedAt})=>({fileId,...source,updatedAt}));
    const last=page.items[4];
    scan.after=last?{at:last.updatedAt,fileId:last.fileId}:null;
    return;
  }
  if(scan.phase==='index'){
    try{
      const page=await searchFiles({query:scan.query,limit:5,literal:true,...(scan.after?{cursor:scan.after}:{})});
      const files=page.items.length?await fileSummaries(page.items.map(hit=>hit.fileId)):[];
      scan.files=files.filter(file=>isNoteFile(file)&&page.items.some(hit=>hit.fileId===file.fileId&&hit.versionId===file.versionId));
      scan.after=page.nextCursor;
      return;
    }catch(error){
      if(error?.code!=='plugin_index_not_ready')throw error;
      scan.phase='body';
      scan.after=undefined;
    }
  }
  const page=await listFiles({limit:scan.phase==='body'?20:5,fileExtension:'md',newestUpdated:true,...(scan.after?{cursor:scan.after}:{})});
  verifyState(scan,page.state);
  if(scan.phase==='title'&&!scan.after&&page.totalCount>5&&utf8Length(scan.query)<=640&&!/[^\u0020-\u007e\u3400-\u9fff]/.test(scan.query)){
    const published=await listFiles({fileExtension:'md',pathPrefix:'docs',limit:1});
    verifyState(scan,published.state);
    if(page.totalCount===published.totalCount){
      scan.filtered=true;
      return candidates(scan);
    }
  }
  scan.files=page.items.filter(file=>isNoteFile(file)&&(scan.phase==='title'||!scan.excludedBodies.has(file.fileId)));
  if(scan.phase==='title'&&scan.files.length){
    const files=await fileSummaries(scan.files.map(file=>file.fileId));
    scan.files=scan.files.map(file=>{
      const current=files.find(row=>row.fileId===file.fileId);
      if(!current||current.versionId!==file.versionId||current.contentHash!==file.contentHash)rejectOperation('conflict');
      return current;
    });
  }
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
  const saved=scan.entityId&&positions.get(positionKey);
  const range=scan.range??(saved?.id===id&&saved.contentHash===file.contentHash
    ?saved.range:{offset:bodyOffset,tail:''});
  const result=scan.firstBody&&range.offset===bodyOffset
    ?matchText(scan.firstBody,'',scan.needle):await matchBodyChunk(file,range,scan.needle);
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
     !Number.isInteger(limit)||limit<1||limit>5||entityId!==undefined&&(!isReeflatId(entityId)||cursor!==undefined))
    rejectOperation('invalid_argument');
  query=query.trim();
  const items=[];
  let scan;
  if(cursor!==undefined){
    scan=scans.get(cursor);
    if(!scan||scan.query!==query||scan.locale!==locale||scan.limit!==limit)rejectOperation('conflict');
    verifyState(scan,(await listFiles({fileExtension:'md',limit:1})).state);
    scan={...scan,files:[...scan.files],starts:[...scan.starts],contains:[...scan.contains],matched:new Set(scan.matched)};
  }else{
    scan={query,locale,limit,entityId,titleNeedle:titleKey(query),needle:query.toLowerCase(),
      phase:entityId?'entity':'title',files:[],starts:[],contains:[],matched:new Set(),excludedBodies:new Set()};
    if(entityId)scan.files=(await fileSummaries([entityId])).filter(file=>file.fileId===entityId&&isNoteFile(file));
  }
  const started=Date.now();
  let reads=0,pages=0;
  for(let step=0;step<40&&items.length<limit&&reads<8;step++){
    if(!scan.files.length){
      if(entityId)break;
      if(scan.after===null){
        if(scan.phase!=='title')return {items};
        if(scan.starts.length||scan.contains.length)break;
        scan.phase='index';
        scan.after=undefined;
        if(items.length)break;
      }
      if(++pages>8)break;
      await candidates(scan);
    }
    if(scan.files.length){
      if(scan.phase!=='title'||!scan.files[0].display||!scan.files[0].updatedAt)reads++;
      if(await inspectCandidate(scan,items)){
        scan.files.shift();
        scan.header=scan.range=scan.firstBody=undefined;
      }
    }
    if(!entityId&&(Date.now()-started>=100||scan.starts.length+scan.contains.length>=40))break;
  }
  if(entityId)return {items};
  items.push(...scan.starts.splice(0,limit-items.length));
  items.push(...scan.contains.splice(0,limit-items.length));
  if(!scan.files.length&&scan.after===null&&scan.phase!=='title')return {items};
  const preparing=items.length<limit;
  const nextCursor=(preparing?'prepare:':'page:')+(++sequence);
  remember(scans,nextCursor,scan,8);
  return {items,nextCursor,preparing};
}
