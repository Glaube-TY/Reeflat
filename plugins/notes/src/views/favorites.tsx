import {translate} from '../../i18n/messages.mts';
import {lazy,Suspense,useCallback} from 'react';
import {isReeflatId} from '@reeflat/contracts';
import {SummaryList,type SummaryPage} from '../../../../packages/ui/src/summary-react';
import {isDocumentIcon,type DocumentIconValue} from '../../../../sdk/plugin/document-icon.js';
import {noteSortMenu,noteSummaryLabels,sortOrders,useNoteListPreferences,type NoteSummaryProps,type NoteSortOrder} from '../summary-options';

const PreviewEditor=lazy(()=>import('./main'));
type FavoritePage={items:{fileId:string;title:string;icon:DocumentIconValue}[];nextCursor:string|null};
const fields=['favorited','updated','created'] as const;
type FavoritePreferences={sortBy:typeof fields[number];sortOrder:NoteSortOrder};
const defaults:FavoritePreferences={sortBy:'favorited',sortOrder:'desc'};
function readPreferences(value:unknown):FavoritePreferences{
 const preferences=value as FavoritePreferences;
 if(!preferences||!fields.includes(preferences.sortBy)||!sortOrders.includes(preferences.sortOrder))throw Error('Invalid favorite note preferences');
 return preferences;
}

export default function FavoriteNotes(props:NoteSummaryProps){
 const {invoke,locale,openDetail,visible,version}=props,zh=locale==='zh';
 const {preferences,disabled,choose}=useNoteListPreferences(props,'favorite',defaults,readPreferences);
 const {sortBy,sortOrder}=preferences??defaults;
 const load=useCallback(async(signal:AbortSignal)=>{
  async function read(after:string|undefined,signal:AbortSignal):Promise<SummaryPage>{
   signal.throwIfAborted();
   const page=await invoke('favorites-page',{sortBy,sortOrder,...(after?{cursor:after}:{})}) as FavoritePage;
   signal.throwIfAborted();
   if(!Array.isArray(page?.items)||page.items.length>5||page.nextCursor!==null&&
     (typeof page.nextCursor!=='string'||!page.nextCursor||page.nextCursor.length>4096||page.nextCursor===after))throw Error('Invalid favorite notes page');
   const seen=new Set<string>();
   const items=page.items.map(row=>{
    if(!isReeflatId(row?.fileId)||seen.has(row.fileId)||typeof row.title!=='string'||!isDocumentIcon(row.icon))throw Error('Invalid favorite note');
    seen.add(row.fileId);
    return {id:row.fileId,title:row.title,icon:row.icon};
   });
   const next=page.nextCursor;
   return {items,next:next?signal=>read(next,signal):undefined};
  }
  return read(undefined,signal);
 },[invoke,sortBy,sortOrder]);
 return <SummaryList {...props} labels={noteSummaryLabels(props.locale)} readOnly={false} visible={visible&&!!preferences} version={version+'/'+sortBy+'/'+sortOrder}
  title={translate(zh, "notes.favoriteNotes")} empty={props.openPrimary?translate(zh,"notes.noFavoriteNotes"):translate(zh, "notes.rightClickANoteInTheDocumentTree")}
  menu={dismiss=>[noteSortMenu(locale,fields,{sortBy,sortOrder},disabled,change=>choose(change,dismiss))]}
  load={load} onOpen={id=>openDetail('main','open-source-note',{id},true)}
  renderPreview={(item,protect,open)=><Suspense fallback={<p role="status">{translate(zh, "notes.loading2")}</p>}>
   <PreviewEditor key={item.id} {...props} compact={{id:item.id,protect,open}}/>
  </Suspense>}/>;
}
