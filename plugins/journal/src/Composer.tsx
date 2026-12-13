import {useCallback, useEffect, useLayoutEffect, useRef, useState, type RefObject} from 'react';
import {newReeflatId, type ViewLifecycle} from '@reeflat/contracts';
import {Editor, type MarkdownHandle} from '../../../packages/markdown/src/Editor';
import {referenceTitle} from '../../../packages/markdown/src/references';
import {Icon} from '../../../sdk/plugin/icons-react.js';
import {confirm, notify} from '../../../sdk/plugin/ui.js';
import {DialogTrigger, type DialogControl} from '../../../sdk/plugin/dialog-react';
import {AttachmentIcon, Attachments, journalImage} from './Attachments';
import {calendarDate, dateInput, isDay, timeLabel} from './dates.js';
import {AssetImportError, blankEntry, contentLimit, draftFrom, isRejected, sameInput, type Draft, type Entry, type JournalClient, type Mood, type SaveAttachment, type Translate} from './client';
import {MoodPicker} from './MoodPicker';
import {Templates} from './Templates';

export type CloseEntry = () => Promise<{allowed: boolean; retained?: Draft}>;

export function Composer({initial, recovered, jot, targetDay, showTargetDay, client, t, locale, readOnly, lifecycle, closeRef,
 onSaved, onRemove, onClose, onExpand, onJotPending, onJotMood, saveAttachment, onShare}: {
 initial: Draft;
 recovered: boolean;
 jot: boolean;
 targetDay: number;
 showTargetDay: boolean;
 client: JournalClient;
 t: Translate;
 locale: 'zh' | 'en';
 readOnly: boolean;
 lifecycle: ViewLifecycle;
 closeRef: RefObject<CloseEntry | undefined>;
 onSaved: (entry: Entry) => void;
 onRemove: (entryId: string) => void;
 onClose: () => void;
 onExpand: () => void;
 onJotPending: (pending: boolean) => void;
 onJotMood: (mood: Mood | null) => void;
 saveAttachment?: SaveAttachment;
 onShare?: (entry:Entry)=>void;
}) {
 const [item, setItem] = useState(initial);
 const draft = useRef(initial);
 const base = useRef<Entry | null>(recovered ? null : initial);
 const [state, setState] = useState<'idle' | 'saving' | 'saved' | 'failed'>(recovered ? 'failed' : initial.revision ? 'saved' : 'idle');
 const [durable, setDurable] = useState(recovered);
 const [protectionFailed, setProtectionFailed] = useState(false);
 const [cleanupFailed, setCleanupFailed] = useState(false);
 const [composing, setComposing] = useState(false);
 const compositionActive = useRef(false);
 const [removed, setRemoved] = useState(false);
 const [removalRequest, setRemovalRequest] = useState<string | null>(null);
 const writing = useRef<Promise<boolean> | null>(null);
 const protecting = useRef<Promise<boolean> | null>(null);
 const protectedSource = useRef(recovered ? initial : null);
 const savedDraftId = useRef(recovered ? initial.entryId : null);
 const [uploading, setUploading] = useState(false);
 const [attachmentError, setAttachmentError] = useState<AssetImportError | null>(null);
 const [expanded, setExpanded] = useState(false);
 const [pinnedDay, setPinnedDay] = useState(false);
 const [jotSaved, setJotSaved] = useState(false);
 const [showToolbar, setShowToolbar] = useState(false);
 const picker = useRef<HTMLInputElement>(null);
 const editor = useRef<MarkdownHandle>(null);
 const region = useRef<HTMLElement>(null);
 const busy = useRef(false);
 const attachmentDialog = useRef<DialogControl>(null);
 const templateDialog = useRef<DialogControl>(null);
 const [selectedAsset, setSelectedAsset] = useState<string | null>(null);

 const update = (value: Draft) => {
  draft.current = value;
  setItem(value);
 };
 const focusEditor = () => region.current?.querySelector<HTMLElement>('[data-rf-part="markdown-input"]')?.focus({preventScroll: true});
 useLayoutEffect(() => {if (!jot && !readOnly) focusEditor();}, [jot, readOnly]);

 const substantive = (value: Entry) => !!value.body.trim() || value.mood !== null;
 const dirty = () => !!draft.current.attempt || draft.current.conflict || !base.current || !sameInput(base.current, draft.current);
 const pendingInput = substantive(item) || !!item.attempt || item.conflict || cleanupFailed || uploading || !!attachmentError;
 useLayoutEffect(() => onJotPending(jot && (pendingInput || expanded)), [jot, pendingInput, expanded, onJotPending]);
 const resourceFailure = () => notify(t("journal.attachmentNotSavedTheSelectedFileIsKept"), {key: 'journal-attachment', tone: 'error'});

 function compositionChanged(active: boolean) {
  compositionActive.current = active;
  setComposing(active);
 }

 async function protect(snapshot?: Draft): Promise<boolean> {
  while (protecting.current) await protecting.current;
  const value = snapshot ?? draft.current;
  if (protectedSource.current === value) return true;
  savedDraftId.current = value.entryId;
  const task = client.protectDraft(value).then(() => {
   protectedSource.current = value;
   setProtectionFailed(false);
   setDurable(draft.current === value);
   return true;
  }).catch(() => {
   setProtectionFailed(true);
   setDurable(false);
   return false;
  });
  protecting.current = task;
  try { return await task; }
  finally { if (protecting.current === task) protecting.current = null; }
 }

 async function clearProtection() {
  while (protecting.current) await protecting.current;
  const entryId = savedDraftId.current;
  if (!entryId) return true;
  const task = client.clearDraft(entryId).then(() => {
   savedDraftId.current = null;
   protectedSource.current = null;
   setDurable(false);
   setCleanupFailed(false);
   setProtectionFailed(false);
   return true;
  }).catch(() => {
   setCleanupFailed(true);
   return false;
  });
  protecting.current = task;
  try { return await task; }
  finally { if (protecting.current === task) protecting.current = null; }
 }

 async function adopt(value: Entry, submitted: Entry) {
  base.current = value;
  const current = draft.current;
  const next = sameInput(current, submitted) ? draftFrom(value) :
   {...current, revision: value.revision, versionId: value.versionId, attempt: null, conflict: false};
  update(next);
  onSaved(value);
  if (sameInput(next, value)) await clearProtection();
  else if (savedDraftId.current) await protect(next);
  setState('saved');
 }

 async function commit(retry = false): Promise<boolean> {
  if (writing.current) return writing.current;
  if (removed || !dirty()) return clearProtection();
  if (compositionActive.current || readOnly || busy.current || (!retry && state === 'failed')) return false;
  const current = draft.current;
  if (!substantive(current) && current.revision === 0 && !current.attempt && !current.conflict) return clearProtection();
  const work = async () => {
   if (current.conflict || !substantive(current) && !current.attempt || contentLimit(current) && !current.attempt) {
    setState('failed');
    await protect();
    return false;
   }
   setState('saving');
   const requestId = current.attempt?.requestId ?? newReeflatId();
   try {
    if (current.attempt) {
     const result = await client.outcome(requestId, current, current.attempt.revision, true);
     if (result?.outcome === 'rejected') {
      update({...draft.current, attempt: null, conflict: result.error === 'conflict' || result.error === 'not_found'});
      setState('failed');
      await protect();
      return false;
     }
     if (result?.outcome !== 'confirmed') throw Error('unconfirmed');
     const latest = await client.entry(current.entryId);
     if (!latest || latest.revision !== result.revision || latest.versionId !== result.versionId) {
      update({...draft.current, attempt: null, conflict: true});
      setState('failed');
      await protect();
      return false;
     }
     await adopt(latest, latest);
     return true;
    }
    if (jot || savedDraftId.current) {
     const attempted = {...current, attempt: {requestId, revision: current.revision}};
     if (!await protect(attempted)) {
      setState('failed');
      return false;
     }
    }
    const saved = await client.save(current, requestId);
    await adopt({...current, ...saved}, current);
    return true;
   } catch (error) {
    const rejected = !current.attempt && isRejected(error);
    update({...draft.current, attempt: rejected ? null : current.attempt ?? {requestId, revision: current.revision},
     conflict: rejected && ['conflict', 'not_found'].includes(error.code)});
    setState('failed');
    await protect();
    return false;
   }
  };
  const flight = work();
  writing.current = flight;
  try { return await flight; }
  finally { if (writing.current === flight) writing.current = null; }
 }

 async function close(): ReturnType<CloseEntry> {
  if (busy.current || attachmentError || compositionActive.current) return {allowed: false};
  if (writing.current) await writing.current;
  while (!busy.current && !compositionActive.current) {
   const current = draft.current;
   if (!dirty() || !substantive(current) && !current.revision && !current.attempt && !current.conflict) {
    if (!await clearProtection()) return {allowed: false};
    if (current === draft.current) return {allowed: !busy.current && !compositionActive.current};
   } else if (jot || !await commit()) {
    const kept = await protect();
    if (!kept || busy.current || compositionActive.current) return {allowed: false};
    if (protectedSource.current === draft.current) return {allowed: true, retained: draft.current};
   }
  }
  return {allowed: false};
 }
 const beforeRetire = useRef(close);
 beforeRetire.current = close;
 useEffect(() => lifecycle.beforeRetire(async () => (await beforeRetire.current()).allowed), [lifecycle]);
 useLayoutEffect(() => {
  const requestClose = () => beforeRetire.current();
  closeRef.current = requestClose;
  return () => {if (closeRef.current === requestClose) closeRef.current = undefined;};
 }, [closeRef]);
 useEffect(() => {
  if (composing || readOnly || state === 'saving' || uploading || !dirty()) return;
  const timer = setTimeout(() => {
   if (writing.current || busy.current || compositionActive.current) return;
   if (jot && !substantive(item) && !item.attempt && !item.revision && !item.conflict) {
    void clearProtection();
    setState('idle');
   } else if (jot || state === 'failed') {
    void protect();
   } else {
    void commit();
   }
  }, 260);
  return () => clearTimeout(timer);
 }, [item, state, readOnly, composing, jot, uploading]);

 function updateJot(changes: Partial<Pick<Draft, 'body' | 'mood' | 'day'>>) {
  const current = draft.current;
  const firstChange = !substantive(current) && !current.attempt && !current.revision;
  const now = new Date();
  update({...current, ...(firstChange ? {day: pinnedDay ? current.day : targetDay, minutes: now.getHours() * 60 + now.getMinutes()} : {}), ...changes});
  setJotSaved(false);
 }

 async function addAttachments(files: File[], original?: AssetImportError) {
  if (busy.current || !files.length) return;
  busy.current = true;
  setUploading(true);
  setAttachmentError(null);
  try {
   for (const file of files) {
    if (!file.size || file.size > 1048576) {
     notify(t("journal.chooseAttachmentsUpTo1Mb"), {key: 'journal-attachment-size', tone: 'error'});
     continue;
    }
    const link = await client.importAttachment(file, original);
    if (!editor.current?.insert('\n' + link + '\n')) {
     const body = draft.current.body + '\n' + link + '\n';
     if (jot) updateJot({body});
     else update({...draft.current, body});
    }
   }
  } catch (error) {
   if (error instanceof AssetImportError) setAttachmentError(error);
   resourceFailure();
  } finally {
   busy.current = false;
   setUploading(false);
  }
 }

 const resolveImage = useCallback(async (_href: string, reference?: string) => {
  const id = referenceTitle(reference ?? '')?.[2];
  if (!id) throw Error('not_found');
  return journalImage(client, id);
 }, [client]);

 async function keepAsNew() {
  if (writing.current || readOnly || busy.current || composing) return;
  busy.current = true;
  try {
   if (protecting.current) await protecting.current;
   const current = draft.current;
   const nextBase = blankEntry(current.day);
   const next = {...current, entryId: nextBase.entryId, revision: 0, versionId: null, attempt: null, conflict: false};
   await client.protectDraft(next, current.entryId);
   const latest = draft.current;
   savedDraftId.current = next.entryId;
   protectedSource.current = next;
   base.current = nextBase;
   update({...latest, entryId: next.entryId, revision: 0, versionId: null, attempt: null, conflict: false});
   setState('idle');
  } catch {
   notify(t("journal.couldNotSaveAsNewYourInputIs"), {tone: 'error', key: 'journal-save-new'});
  } finally {
   busy.current = false;
  }
 }

 async function remove() {
  if (!base.current?.revision || dirty() || readOnly || busy.current || !removalRequest && !await confirm({
   label: t("journal.deleteThisEntry"),
   message: t("journal.restoreThisEntryFromRecentlyDeletedIfYou"),
   confirmLabel: t("journal.delete"), cancelLabel: t("journal.cancel"), tone: 'danger',
  })) return;
  if (dirty() || busy.current || composing) return;
  const current = draft.current;
  const requestId = removalRequest ?? newReeflatId();
  busy.current = true;
  setRemovalRequest(requestId);
  try {
   if (!removalRequest) {
    try { await client.remove(current, requestId); }
    catch (error) {
     if (isRejected(error)) {
      setRemovalRequest(null);
      throw error;
     }
     if ((await client.outcome(requestId, current))?.outcome !== 'confirmed') throw error;
    }
   } else {
    const result = await client.outcome(requestId, current);
    if (result?.outcome === 'rejected') setRemovalRequest(null);
    if (result?.outcome !== 'confirmed') throw Error('unconfirmed');
   }
   setRemoved(true);
   onRemove(current.entryId);
  } catch {
   notify(t("journal.deletionIsUnconfirmed"), {key: 'journal-remove', tone: 'error'});
  } finally {
   busy.current = false;
  }
 }

 const errorText = item.conflict ? t("journal.theOriginalEntryChangedYourInputIsKept") :
  contentLimit(item) && !item.attempt ? t("journal.shortenTheEntryTo64KibAndTry") :
  durable ? t("journal.saveIncompleteDraftKeptOnThisDevice") :
  t("journal.saveIncompleteYourInputIsHere");

 function openFull() {
  if (readOnly || busy.current || writing.current || compositionActive.current) return;
  if (!substantive(draft.current) && !draft.current.attempt && !draft.current.revision) updateJot({});
  onExpand();
 }

 async function submitJot() {
  if (readOnly || busy.current || writing.current || compositionActive.current) return;
  if (!await commit(true) || dirty() || savedDraftId.current) return;
  const next = draftFrom(blankEntry(targetDay));
  base.current = next;
  update(next);
  setState('idle');
  setPinnedDay(false);
  setExpanded(false);
  setJotSaved(true);
  if (region.current?.contains(document.activeElement)) {
   region.current.querySelector<HTMLTextAreaElement>('textarea')?.blur();
  }
 }

 function completeTemplate(text: string) {
  const insertion = text && draft.current.body.trim() ? '\n\n' + text : text;
  if (insertion && !editor.current?.insert(insertion)) return;
  templateDialog.current?.close();
  requestAnimationFrame(focusEditor);
 }

 const jotDay = pinnedDay || pendingInput ? item.day : targetDay;
 useLayoutEffect(() => onJotMood(jot && jotDay === targetDay ? item.mood : null), [jot, jotDay, targetDay, item.mood, onJotMood]);
 const saving = state === 'saving';
 const attachmentInput = <input ref={picker} type="file" multiple hidden aria-label={t("journal.chooseJournalAttachments")} onChange={event => {
  const files = [...event.target.files ?? []];
  event.target.value = '';
  void addAttachments(files);
 }}/>;
 const addAttachmentButton = <button type="button" data-rf-variant="ghost" data-rf-size="icon"
  aria-label={t("journal.addAttachment")} title={t("journal.addAttachment")} disabled={readOnly || uploading || composing || jot && saving}
  onClick={() => picker.current?.click()}><AttachmentIcon/></button>;
 const fullWritingButton = <button type="button" data-rf-variant="ghost" data-rf-size="icon"
  aria-label={t("journal.expandToEditor")} title={t("journal.expandToEditor")} disabled={readOnly || saving || uploading || composing}
  onClick={openFull}><Icon name="reeflat-expand"/></button>;
 const moodPicker = <MoodPicker value={item.mood} t={t} disabled={readOnly || composing || jot && saving}
  onChange={mood => jot ? updateJot({mood}) : update({...draft.current, mood})}/>;
 const attachmentStatus = <>
  {uploading && <p className="journal-save" role="status">{t("journal.savingAttachment")}</p>}
  {attachmentError && <div className="journal-save" role="alert">{attachmentError.file.name}
   <button type="button" data-rf-variant="text" disabled={readOnly || uploading} onClick={() => void addAttachments([attachmentError.file], attachmentError)}>{t("journal.resumeImport")}</button>
   <button type="button" data-rf-variant="text" onClick={() => setAttachmentError(null)}>{t("journal.stopImport")}</button>
  </div>}
 </>;
 const saveProblem = state === 'failed' ? <div className="journal-save" role="alert">{errorText}
  {item.conflict ? <button type="button" data-rf-variant="text" disabled={readOnly} onClick={() => void keepAsNew()}>{t("journal.saveAsANewEntry")}</button> :
   <button type="button" data-rf-variant="text" disabled={readOnly || composing || uploading} onClick={() => void (jot ? submitJot() : commit(true))}>
    {item.attempt ? t("journal.checkSave") : t("journal.retrySave")}
   </button>}
 </div> : cleanupFailed ? <div className="journal-save" role="alert">
  {t("journal.theDraftRemainsOnThisDevice")}
  <button type="button" data-rf-variant="text" disabled={readOnly} onClick={() => void (jot && item.revision ? submitJot() : clearProtection())}>
   {t("journal.clearDraft")}
  </button>
 </div> : protectionFailed && <p className="journal-save" role="alert">{t("journal.draftNotProtectedKeepThisPageOpen")}</p>;

 if (jot) return <section ref={region} className="journal-jot" data-expanded={expanded} aria-label={t("journal.quickJot")}
  onBlur={event => {
   if (!region.current?.contains(event.relatedTarget) && !pendingInput && !compositionActive.current) setExpanded(false);
  }}>
  <div className="journal-jot-input">
   <textarea aria-label={t("journal.quickJotBody")} placeholder={t("journal.jotDownThisMoment")}
    rows={expanded ? 3 : 1} value={item.body} readOnly={readOnly || saving} onFocus={() => {if (!readOnly) setExpanded(true);}}
    onChange={event => updateJot({body: event.target.value})} onCompositionStart={() => compositionChanged(true)}
    onCompositionEnd={event => {updateJot({body: event.currentTarget.value}); compositionChanged(false);}}
    onKeyDown={event => {
     if (event.key !== 'Enter' || !event.ctrlKey && !event.metaKey || event.nativeEvent.isComposing || event.keyCode === 229 || compositionActive.current) return;
     event.preventDefault();
     if (substantive(draft.current) || draft.current.attempt) void submitJot();
    }}/>
   {!expanded && fullWritingButton}
  </div>
  {expanded && <div className="journal-jot-tools">
   {moodPicker}
   <div className="journal-edit-tools">
    {addAttachmentButton}{fullWritingButton}
   </div>
   <button type="button" className="journal-jot-submit" data-rf-variant="primary"
    disabled={readOnly || composing || saving || uploading || state === 'failed' || !substantive(item)}
    onClick={() => void submitJot()}>{t("journal.saveJot")}</button>
  </div>}
  {(showTargetDay || jotDay !== targetDay) && <div className="journal-jot-date">
   <span>{t("journal.entryDate")}</span>
   <DialogTrigger label={t("journal.changeJotDate")} variant="text" disabled={readOnly || saving || !!item.attempt}
    options={{position: 'anchor'}} content={() => <label className="journal-form">{t("journal.jotDate")}
     <input type="date" min="0001-01-01" max="9999-12-31" value={dateInput(jotDay)} onChange={event => {
      const day = Number(event.target.value.replaceAll('-', ''));
      if (isDay(day)) {setPinnedDay(true); updateJot({day});}
     }}/>
    </label>}>
    {new Intl.DateTimeFormat(locale, {year: 'numeric', month: 'short', day: 'numeric'}).format(calendarDate(jotDay))}
   </DialogTrigger>
  </div>}
  {attachmentInput}{attachmentStatus}{saveProblem}
  <span className="journal-save" role="status">{saving ? t("journal.saving") : jotSaved ? t("journal.jotSaved") : ''}</span>
 </section>;

 const displayDate = new Intl.DateTimeFormat(locale, {month: 'short', day: 'numeric', year: 'numeric'}).format(calendarDate(item.day));
 return <section className="journal-composer" ref={region} aria-label={t("journal.journalEditor")}>
  <div className="journal-editbar">
   <div className="journal-edit-tools">
    <button type="button" data-rf-variant="ghost" data-rf-size="icon" aria-label={t("journal.backToEntries")}
     title={t("journal.backToEntries")} onClick={onClose}><Icon name="reeflat-chevron-left"/></button>
    {readOnly ? <time dateTime={dateInput(item.day) + 'T' + timeLabel(item.minutes)}>{displayDate} {timeLabel(item.minutes)}</time> :
     <DialogTrigger label={t("journal.changeEntryDateAndTime")} variant="text" options={{position: 'anchor'}}
      content={() => <section className="journal-form">
       <label>{t("journal.entryDate2")}
        <input type="date" min="0001-01-01" max="9999-12-31" value={dateInput(item.day)}
         onChange={event => {const day = Number(event.target.value.replaceAll('-', '')); if (isDay(day)) update({...draft.current, day});}}/>
       </label>
       <label>{t("journal.entryTime")}
        <input type="time" value={timeLabel(item.minutes)} onChange={event => {
         const [hour, minute] = event.target.value.split(':').map(Number);
         if (Number.isInteger(minute)) update({...draft.current, minutes: hour * 60 + minute});
        }}/>
       </label>
      </section>}>
      <span>{displayDate}</span><span className="journal-entry-time">{timeLabel(item.minutes)}</span>
     </DialogTrigger>}
   </div>
   <div className="journal-edit-tools">
    {!!item.revision && onShare && <button type="button" data-rf-variant="ghost" data-rf-size="icon" aria-label={t("journal.shareWithAssistant")} title={t("journal.shareWithAssistant")} onClick={()=>onShare(base.current??item)}><Icon name="reeflat-assistant"/></button>}
    {!readOnly && <>
     <DialogTrigger control={templateDialog} label={t("journal.writingTemplates")} variant="ghost" size="icon"
      disabled={composing} options={{position: 'anchor', width: 322}}
      content={() => <Templates expanded t={t} onInsert={completeTemplate}/>}><Icon name="reeflat-list"/></DialogTrigger>
     <button type="button" data-rf-variant="ghost" data-rf-size="icon" aria-pressed={showToolbar} aria-label={t("journal.toggleFormattingToolbar")}
      title={t("journal.toggleFormattingToolbar")} onClick={() => setShowToolbar(value => !value)}><Icon name="reeflat-type"/></button>
     {addAttachmentButton}
    </>}
    {item.body.includes(' "rf-asset:') && <DialogTrigger control={attachmentDialog} label={t("journal.viewAttachments")} variant="ghost" size="icon"
     content={() => <Attachments body={item.body} selected={selectedAsset} client={client} t={t} saveAttachment={saveAttachment}/>}>
     <Icon name="reeflat-link"/>
    </DialogTrigger>}
    {!!item.revision && !readOnly && <button type="button" data-rf-variant="ghost" data-rf-size="icon" aria-label={removalRequest ? t("journal.checkDeletion") : t("journal.deleteEntry")}
     title={removalRequest ? t("journal.checkDeletion") : t("journal.deleteEntry")} disabled={state !== 'saved' || dirty()}
     onClick={() => void remove()}><Icon name="reeflat-delete"/></button>}
   </div>
   {attachmentInput}
  </div>
  {!readOnly && !item.revision && !item.body.trim() && !item.attempt && <Templates t={t} onInsert={completeTemplate}/>}
  <Editor source={item.body} onChange={body => {if (body !== draft.current.body) update({...draft.current, body});}}
   label={t("journal.journalBody")} profile="compact" locale={locale} readOnly={readOnly} protectComposition onCompositionChange={compositionChanged}
   options={{mode: readOnly ? 'preview' : 'live', toolbar: showToolbar, placeholder: t("journal.captureThisMoment")}}
   onOpenLink={(_uri, reference) => {
    const assetId = referenceTitle(reference ?? '')?.[2];
    if (!assetId || !attachmentDialog.current) throw Error('not_found');
    setSelectedAsset(assetId);
    attachmentDialog.current.open();
   }}
   onResolveImage={resolveImage} handle={editor}/>
  <div className="journal-composer-details">
   {moodPicker}
   <div className="journal-composer-status">
    <span>{Array.from(item.body).length}{t("journal.chars")}</span>
    <span role="status">{saving ? t("journal.saving") : state === 'saved' && !dirty() ? t("journal.savedLocally") : ''}</span>
   </div>
  </div>
  {attachmentStatus}{saveProblem}
 </section>;
}
