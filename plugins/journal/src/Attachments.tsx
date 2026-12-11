import {useEffect, useMemo, useState} from 'react';
import {assetDataURL} from '../../../sdk/plugin/assets-client';
import {markdownReferences} from '../../../packages/markdown/src/references';
import {safeAttachmentName, type JournalClient, type SaveAttachment, type Translate} from './client';

const imageTypes = new Set(['image/png', 'image/jpeg', 'image/gif', 'image/webp']);
const recentImages = new WeakMap<JournalClient, Map<string, Promise<string>>>();

export function AttachmentIcon({size = 18}: {size?: number}) {
 return <svg aria-hidden="true" width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor"
  strokeWidth="var(--rf-icon-stroke-width)" strokeLinecap="round" strokeLinejoin="round">
  <path d="M20 11.5 11.7 20a5 5 0 0 1-7-7.1l9.2-9.2a3 3 0 0 1 4.3 4.3L9 17.2a1 1 0 0 1-1.4-1.4l8.2-8.2"/>
 </svg>;
}

export function journalImage(client: JournalClient, id: string) {
 let images = recentImages.get(client);
 if (!images) {
  images = new Map();
  recentImages.set(client, images);
 }
 const cached = images.get(id);
 if (cached) {
  images.delete(id);
  images.set(id, cached);
  return cached;
 }
 const pending = client.readAttachment(id).then(file => {
  if (!imageTypes.has(file.mime)) throw Error('invalid_image');
  return assetDataURL(file.bytes, file.mime);
 });
 if (images.size >= 12) images.delete(images.keys().next().value!);
 images.set(id, pending);
 void pending.catch(() => {if (images.get(id) === pending) images.delete(id);});
 return pending;
}

export function Attachments({body, selected, client, t, saveAttachment}: {
 body: string; selected: string | null; client: JournalClient; t: Translate; saveAttachment?: SaveAttachment;
}) {
 const links = useMemo(() => {
  const assets = new Map<string, string>();
  for (const ref of markdownReferences(body)) {
   if (ref.kind !== 'asset' || assets.has(ref.id)) continue;
   const before = body.slice(Math.max(0, ref.from - 520), ref.from);
   const label = /\[((?:\\.|[^\\\[\]\n])*)\]\($/.exec(before)?.[1]?.replace(/\\([\\\[\]])/g, '$1');
   assets.set(ref.id, label || t("journal.attachment"));
  }
  return assets;
 }, [body, t]);
 const [id, setId] = useState(selected ?? links.keys().next().value ?? '');
 const [file, setFile] = useState<{id: string; name: string; url: string; bytes: Uint8Array; preview: string}>();
 const [error, setError] = useState(false);
 const [saving, setSaving] = useState(false);
 const [saved, setSaved] = useState(false);

 useEffect(() => {
  if (!id) return;
  let live = true, url = '';
  setError(false);
  setSaved(false);
  setFile(undefined);
  void client.attachment(id).then(async metadata => {
   const asset = await client.readAttachment(id, metadata.revision);
   if (!live) return;
   const image = imageTypes.has(asset.mime);
   url = URL.createObjectURL(new Blob([asset.bytes as Uint8Array<ArrayBuffer>], {type: image ? asset.mime : 'application/octet-stream'}));
   setFile({id, name: safeAttachmentName(metadata.name), url, bytes: asset.bytes, preview: image ? assetDataURL(asset.bytes, asset.mime) : ''});
  }).catch(() => {if (live) setError(true);});
  return () => {live = false; if (url) URL.revokeObjectURL(url);};
 }, [id, client]);

 if (!links.size) return <p data-rf-ui="empty">{t("journal.noAttachments")}</p>;
 const current = file?.id === id ? file : undefined;
 return <section className="journal-form">
  {links.size > 1 && <label>{t("journal.attachment")}
   <select value={id} disabled={saving} onChange={event => setId(event.target.value)}>
    {[...links].map(([key, name]) => <option key={key} value={key}>{name}</option>)}
   </select>
  </label>}
  {current && <>
   <strong>{current.name}</strong>
   {current.preview && <img className="journal-attachment-image" src={current.preview} alt={current.name}/>}
   {saveAttachment ? <button type="button" data-rf-variant="text" disabled={saving} onClick={() => {
    setSaving(true);
    setError(false);
    void saveAttachment(current.name, current.bytes).then(setSaved).catch(() => setError(true)).finally(() => setSaving(false));
   }}>{t("journal.saveOriginal")}</button> :
    <a data-rf-ui="button" data-rf-variant="text" href={current.url} download={current.name}>{t("journal.downloadOriginal")}</a>}
  </>}
  {error ? <p role="alert">{current ? t("journal.attachmentCouldNotBeSaved") : t("journal.attachmentCouldNotBeRead")}</p> :
   !current && <p role="status">{t("journal.loadingAttachment")}</p>}
  {saved && <p role="status">{t("journal.originalSaved")}</p>}
 </section>;
}
