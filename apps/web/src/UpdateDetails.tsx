import {translate,type Language} from '../../../packages/i18n/messages.mts';
import type {ApplicationUpdate} from './native';
import {updateNotice} from './update-state';

function DownloadProgress({locale,snapshot}:{locale:Language;snapshot:ApplicationUpdate}){
 const received=snapshot.progress?.receivedBytes??0;
 const total=snapshot.progress?snapshot.progress.totalBytes:snapshot.offer?.size;
 const mib=(bytes:number)=>(bytes/1048576).toLocaleString(locale,{minimumFractionDigits:1,maximumFractionDigits:1});
 return <div data-rf-part="update-progress">
  <progress aria-label={translate(locale,'settings.updateDownloading')} max={total||undefined} value={total?received:undefined}/>
  <span>{total?`${mib(received)} / ${mib(total)} MiB · ${Math.floor(received*100/total)}%`:`${mib(received)} MiB`}</span>
 </div>;
}

export function UpdateDetails({locale,snapshot}:{locale:Language;snapshot?:ApplicationUpdate}){
 const hint=updateNotice(snapshot?.edition),offer=snapshot?.offer;
 const date=offer?.pubDate?Date.parse(offer.pubDate):NaN;
 return <>
  {hint&&<p data-rf-part="update-hint">{translate(locale,hint)}</p>}
  {offer&&<>
   <p data-rf-part="about-version">
    <strong>{translate(locale,'settings.updateAvailable')} {offer.version}</strong>
    <span>{translate(locale,offer.channel==='preview'?'settings.releasePreview':'settings.releaseStable')}</span>
    {Number.isFinite(date)&&<time dateTime={offer.pubDate}>{new Date(date).toLocaleDateString(locale,{dateStyle:'short'})}</time>}
    <span>{(offer.size/1048576).toLocaleString(locale,{maximumFractionDigits:1})} MiB</span>
    <span>{offer.source==='github'?'GitHub':'R2'}</span>
   </p>
   <div data-rf-part="update-notes" role="region" tabIndex={0} aria-label={translate(locale,'settings.updateNotes')}>{offer.notes||translate(locale,'settings.updateNoNotes')}</div>
  </>}
  {snapshot?.phase==='downloading'&&<DownloadProgress locale={locale} snapshot={snapshot}/>}
 </>;
}
