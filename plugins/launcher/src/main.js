import {localizedLabels} from '../i18n/messages.mts';
import {
  getEnvironment,resourceDisplay,registerOperation, registerView, rejectOperation, newId, viewContext, openDialog,
  createRecord, updateRecord, getRecord, listRecords, deleteRecord, restoreRecord,
  pendingRecordWrites, recordWriteOutcome, forgetRecordWrite,
  applicationIcon, openApplication, openLink, launchOutcome, commitRecords,
  getViewState,setViewState,listDesktopItems,desktopIcon,openDesktopItem,showDesktopContextMenu,
  getResourceBinding,selectResourceDirectory,listResourceDirectory,resourceEntryIcon,openResourceEntry,showResourceContextMenu,setResourceOptions,
  selectPrograms,programIcon,openProgram,showProgramContextMenu,websiteIcon,normalizeIcon,loadData,lookupData,saveData,removeData,
} from '@reeflat/plugin';

function register(key,handler) {
  registerOperation(key,async input=>{
    try { return await handler(input); }
    catch(error) { if(typeof error?.code==='string') rejectOperation(error.code); throw error; }
  });
}
function values(value) {
  if(!value || typeof value!=='object' || Array.isArray(value) ||
    Object.keys(value).length!==3 || Object.keys(value).some(key=>!['title','kindKey','target'].includes(key)) ||
    typeof value.title!=='string' || !value.title.trim() || value.title.length>512 ||
    !['link','application','local'].includes(value.kindKey) ||
    typeof value.target!=='string' || !value.target || value.target.length>2048)
    rejectOperation('invalid_argument');
  if(value.kindKey==='link') {
    const authority=value.target.replace(/^https?:\/\//i,'').split(/[/?#]/)[0];
    if(!/^https?:\/\//i.test(value.target) || /[\s\u0000-\u001f\u007f]/.test(value.target) ||
      !authority || authority.includes('@')) rejectOperation('invalid_argument');
  }
  if(value.kindKey==='local'&&!/^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(value.target))rejectOperation('invalid_argument');
  return {title:value.title.trim(),kindKey:value.kindKey,target:value.target};
}
async function shortcut(id,includeDeleted=false) {
  const record=await getRecord('shortcut',id,{includeDeleted});
  if(!record) rejectOperation('not_found');
  return record;
}
const ownValues=record=>({title:record.title,kindKey:record.kindKey,target:record.target});
const create=async input=>{await requireKind(input.values?.kindKey);return createRecord('shortcut',{entityId:input.shortcutId,requestId:input.requestId,values:values(input.values)});};
const update=async input=>{await requireKind(input.values?.kindKey);return updateRecord('shortcut',input.shortcutId,{requestId:input.requestId,expectedRevision:input.expectedRevision,values:values(input.values)});};
async function requireKind(kind){const env=await getEnvironment();if(kind==='local'&&!env.capabilities.includes('system.programs.open')||kind==='application'&&!env.capabilities.includes('system.applications.open'))rejectOperation('capability_unavailable');}
const deleted=(input,remove)=>(remove?deleteRecord:restoreRecord)('shortcut',input.shortcutId,
  {requestId:input.requestId,expectedRevision:input.expectedRevision});
const scope=input=>input.panel?{panel:input.panel}:{};
const iconPath=id=>'images/'+id.slice(-2)+'/'+id+'.png';
const desktopNavigationFolders=/^::\{(?:031e4825-7b94-4dc3-b131-e946b44c8dd5|20d04fe0-3aea-1069-a2d8-08002b30309d|f02c1a0d-be21-4350-88b0-7367fc96ef3c)\}$/i;
const launchable=item=>item.kind==='system'?!desktopNavigationFolders.test(item.entryKey):item.kind==='file'&&/\.(exe|com|lnk|url|appref-ms|bat|cmd)$/i.test(item.entryKey);
const navigationFolders=['031e4825-7b94-4dc3-b131-e946b44c8dd5','20d04fe0-3aea-1069-a2d8-08002b30309d','f02c1a0d-be21-4350-88b0-7367fc96ef3c'].flatMap(id=>['::{'+id+'}','::{'+id.toUpperCase()+'}']);
async function browse(input,trash=false){
 const source=input.source??'desktop';if(!['desktop','folder','custom'].includes(source))rejectOperation('invalid_argument');
 const {sort,descending}=resourceDisplay(input);
 if(source==='custom'){
  const {capabilities}=await getEnvironment();
  const filters=[];
  if(!capabilities.includes('system.programs.open'))filters.push({field:'kindKey',op:'ne',value:'local'});
  if(!capabilities.includes('system.applications.open'))filters.push({field:'kindKey',op:'ne',value:'application'});
  const orderBy=sort==='type'?'kindKey':sort==='name'?'title':'createdAt';
  const page=await listRecords('shortcut',{deleted:trash,limit:5,window:true,orderBy,descending,filters,...(input.cursor?{cursor:input.cursor}:{})});
  return {source,bound:true,displayName:null,items:page.items.map(item=>({id:item.shortcutId,title:item.title.slice(0,128),kind:item.kindKey,revision:item.revision,...(item.kindKey==='link'?{uri:item.target}:{})})),nextCursor:page.nextCursor,previousCursor:page.previousCursor??null};
 }
 const cursor=input.cursor?.match(/^([1-9]\d*):(0|[1-9]\d*)$/);
 if(input.cursor!==undefined&&(!cursor||!Number.isSafeInteger(+cursor[1])||!Number.isSafeInteger(+cursor[2])))rejectOperation('invalid_argument');
 const request={sort,descending,limit:20,...(cursor?{snapshot:+cursor[1],offset:+cursor[2]}:{offset:0}),...(input.cancel?{cancel:true}:{})};
 const binding=source==='desktop'?{bound:true,displayName:null}:await getResourceBinding('root',scope(input));
 if(!binding.bound)return {source,...binding,items:[],nextCursor:null};
 const page=source==='desktop'?await listDesktopItems({...request,kinds:['system','file'],exclude:navigationFolders}):await listResourceDirectory('root',{...scope(input),...request});
 const token=offset=>offset==null?null:page.snapshot+':'+offset;
 const position={snapshot:page.snapshot,nextCursor:token(page.nextOffset),previousCursor:token(page.previousOffset),...(page.scanned?{scanned:page.scanned,progressCursor:token(0)}:{})};
 return {source,...binding,items:page.items.filter(launchable).map(item=>({id:item.entryKey,title:item.displayName,kind:item.kind})),...position};
}
const prompt = record=>({kind:'form',title:localizedLabels(record ? "launcher.editShortcut" : "launcher.addWebsite"),
  fields:[
    {key:'title',kind:'text',label:localizedLabels("launcher.name"),initial:record?.title ?? ''},
    ...(record&&record.kindKey!=='link' ? [] :
      [{key:'target',kind:'text',label:localizedLabels("launcher.websiteUrl"),initial:record?.target ?? 'https://'}]),
  ]});
async function edit(record) {
  const context={shortcutId:record?.shortcutId ?? await newId(),requestId:await newId(),
    expectedRevision:record?.revision ?? 0,values:record ? ownValues(record) : {title:'',kindKey:'link',target:''}};
  return openDialog(prompt(record),'save-shortcut',context,'finish-save');
}
async function confirmDeleted(id,remove) {
  const record=await shortcut(id,!remove);
  return openDialog({kind:'confirm',title:localizedLabels(remove ? "launcher.moveToTrash" : "launcher.restoreShortcut"),
    message:{en:record.title,zh:record.title}},'change-deleted',
    {shortcutId:id,requestId:await newId(),expectedRevision:record.revision,remove},'finish-save');
}
registerView('main');
register('environment',getEnvironment);
register('allocate',async()=>({shortcutId:await newId(),requestId:await newId()}));
register('create',create);register('update',update);
register('read',({shortcutId,includeDeleted=false})=>shortcut(shortcutId,includeDeleted));
register('list',input=>listRecords('shortcut',input));
register('delete',input=>deleted(input,true));register('restore',input=>deleted(input,false));
register('pending-writes',pendingRecordWrites);
register('outcome',({requestId})=>recordWriteOutcome(requestId));
register('forget-write',({requestId})=>forgetRecordWrite(requestId));
register('browse',input=>browse(input));register('browse-trash',input=>browse({...input,source:'custom'},true));
register('new-link',()=>edit());
register('edit-shortcut',async({id})=>edit(await shortcut(id)));
register('save-shortcut',async input=>{
  if(!input.confirmed) return null;
  const request={...input.context,values:{...input.context.values,...input.values}};
  const ack=await(request.expectedRevision===0 ? create(request) : update(request));
  return {...ack,requestId:request.requestId};
});
register('finish-save',async({requestId})=>{await forgetRecordWrite(requestId);return null;});
register('delete-shortcut',({id})=>confirmDeleted(id,true));
register('restore-shortcut',({id})=>confirmDeleted(id,false));
register('change-deleted',async input=>{
  if(!input.confirmed) return null;
  const ack=await deleted(input.context,input.context.remove);
  return {...ack,requestId:input.context.requestId};
});
register('launch',async({source='custom',id,panel,requestId,state,expectedRevision})=>{
 if(!['desktop','folder','custom'].includes(source))rejectOperation('invalid_argument');
 if(source==='desktop'){await openDesktopItem(id);return null;}
 if(source==='folder'){await openResourceEntry('root',id,panel?{panel,requestId,state}:{});return null;}
 const record=await shortcut(id);
 if(panel&&record.revision!==expectedRevision)rejectOperation('conflict');
 await requireKind(record.kindKey);
 return await(record.kindKey==='application'?openApplication(record.target):record.kindKey==='local'?openProgram(record.target):openLink(record.target));
});
register('launch-outcome',({requestId})=>launchOutcome(requestId));
register('system-menu',async({source,id})=>{if(!['desktop','folder','custom'].includes(source))rejectOperation('invalid_argument');if(source==='desktop')await showDesktopContextMenu(id);else if(source==='folder')await showResourceContextMenu('root',id);else{const record=await shortcut(id);if(record.kindKey!=='local')rejectOperation('invalid_argument');await showProgramContextMenu(record.target);}return null;});
register('preferences',input=>getViewState(scope(input)));
register('set-preferences',input=>{if(Object.keys(input.value).some(key=>!['source','sort','descending','iconSize','flow'].includes(key))||!['desktop','folder','custom'].includes(input.value.source))rejectOperation('invalid_argument');let display;try{display=resourceDisplay(input.value);}catch{rejectOperation('invalid_argument');}return setViewState({source:input.value.source,...display},input.state,scope(input));});
register('choose-folder',async()=>{const result=await selectResourceDirectory('root');if(!result.cancelled){const binding=await getResourceBinding('root');await setResourceOptions('root',{state:binding.state,hideWindowsShortcutFiles:false,launchableOnly:true});}return result;});
register('add-programs',async()=>{const selected=await selectPrograms();if(selected.cancelled)return {cancelled:true};const mutations=[];for(const item of selected.items){mutations.push({operation:'create',typeKey:'shortcut',entityId:await newId(),expectedRevision:0,values:{title:item.displayName,kindKey:'local',target:item.targetId}});}const requestId=await newId();const result=await commitRecords({requestId,mutations});await forgetRecordWrite(requestId);return {cancelled:false,items:result};});
register('icon',async(input)=>{
 if(!['desktop','folder','custom'].includes(input.source))rejectOperation('invalid_argument');
 const size=input.pixelSize??32;if(![16,24,32,48,64,96,128,192,256].includes(size))rejectOperation('invalid_argument');if(input.source==='desktop')return desktopIcon(input.id,size);if(input.source==='folder')return resourceEntryIcon('root',input.id,size,scope(input));
 const record=await shortcut(input.id);const custom=await loadData(iconPath(record.shortcutId),{format:'base64'});if(custom)return {pngBase64:custom};
 if(record.kindKey==='application')return applicationIcon(record.target,size);if(record.kindKey==='local')return programIcon(record.target,size);return websiteIcon(record.target);
});
register('icon-file',async({id})=>{await shortcut(id);return lookupData(iconPath(id));});
async function checkIconRevision(id,expectedRevision){if(!Number.isSafeInteger(expectedRevision)||expectedRevision<0)rejectOperation('invalid_argument');const file=await lookupData(iconPath(id));if((file?.revision??0)!==expectedRevision)rejectOperation('conflict');}
register('set-icon',async({id,pngBase64,expectedRevision,requestId})=>{await shortcut(id);await checkIconRevision(id,expectedRevision);if(typeof pngBase64!=='string'||pngBase64.length>10924||pngBase64.length%4||!/^iVBORw0KGgo[A-Za-z0-9+/]*={0,2}$/.test(pngBase64))rejectOperation('invalid_argument');const icon=await normalizeIcon(pngBase64);return saveData(iconPath(id),icon.pngBase64,{format:'base64',expectedRevision,requestId});});
register('clear-icon',async({id,expectedRevision,requestId})=>{await shortcut(id);await checkIconRevision(id,expectedRevision);return removeData(iconPath(id),{expectedRevision,requestId});});
