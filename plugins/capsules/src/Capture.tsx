import {translate} from '../i18n/messages.mts';
import {useEffect, useRef, useState, type RefObject} from 'react';
import {newReeflatId} from '@reeflat/contracts';
import {AssetImportError, type ImportIdentity} from '../../../sdk/plugin/assets-client';
import {Icon} from '../../../sdk/plugin/icons-react.js';
import {confirm, notify} from '../../../sdk/plugin/ui.js';
import {isRejected, type CapsuleClient, type CaptureInput, type Locale} from './client';
import {attachmentLimit, fitsBody, isSourceUrl} from './limits';

type Attachment = {file: File; assetId?: string; transfer?: ImportIdentity};
export type CaptureGuard = RefObject<() => Promise<boolean>>;

export function Capture({client, locale, readOnly, onSaved, guard}: {
  client: CapsuleClient; locale: Locale; readOnly: boolean;
  onSaved: () => void; guard: CaptureGuard;
}) {
  const zh = locale === 'zh';
  const [body, setBody] = useState('');
  const [urlInput, setUrlInput] = useState('');
  const [showSourceUrl, setShowSourceUrl] = useState(false);
  const [attachments, setAttachments] = useState<Attachment[]>([]);
  const [busy, setBusy] = useState(false);
  const [uncertain, setUncertain] = useState(false);
  const [isComposing, setComposing] = useState(false);
  const [focused, setFocused] = useState(false);
  const [error, setError] = useState('');
  const composition = useRef(false);
  const picker = useRef<HTMLInputElement>(null);
  const working = useRef(false);
  const attempt = useRef<CaptureInput>(null);
  const automatic = body.trim();
  const sourceUrl = urlInput.trim() || (isSourceUrl(automatic) ? automatic : '');
  const valid = (sourceUrl === '' || isSourceUrl(sourceUrl)) && fitsBody(body);
  const hasInput = Boolean(body.trim() || urlInput.trim() || attachments.length);
  const disabled = readOnly || busy || uncertain;
  const expanded = focused || Boolean(body || urlInput || attachments.length || error) || isComposing || busy || uncertain;

  function changeComposition(active: boolean) {
    composition.current = active;
    setComposing(active);
  }

  useEffect(() => {
    guard.current = async () => {
      if (working.current || attempt.current || composition.current) return false;
      return !hasInput || confirm({
        label: translate(zh, "capsules.discardThisCapture"),
        message: translate(zh, "capsules.thisMaterialHasNotBeenSaved"),
        confirmLabel: translate(zh, "capsules.discard"),
        cancelLabel: translate(zh, "capsules.keepEditing"),
        tone: 'danger',
      });
    };
    return () => {guard.current = async () => true;};
  }, [guard, hasInput, zh]);

  function addFiles(files: File[]) {
    if (disabled || !files.length) return;
    if (files.some(file => file.size < 1 || file.size > 1048576) || attachments.length + files.length > attachmentLimit) {
      setError(translate(zh, "capsules.upTo8Attachments1MibEach"));
      return;
    }
    setAttachments(current => [...current, ...files.map(file => ({file}))]);
    setError('');
  }

  async function save() {
    if (working.current || readOnly || composition.current || !attempt.current && (!hasInput || !valid)) return;
    working.current = true;
    setBusy(true);
    setError('');
    try {
      let outcome;
      if (attempt.current) {
        outcome = await client.captureOutcome(attempt.current);
      } else {
        const prepared = [...attachments];
        for (const [index, item] of attachments.entries()) {
          if (item.assetId) continue;
          try {
            const asset = await client.importAsset(item.file, item.transfer);
            prepared[index] = {...item, assetId: asset.assetId};
          } catch (error) {
            if (error instanceof AssetImportError) prepared[index] = {...item, transfer: error.identity};
            throw error;
          } finally {
            setAttachments([...prepared]);
          }
        }
        const assetIds = [...new Set(prepared.map(item => item.assetId!))];
        attempt.current = {
          capsuleId: newReeflatId(), materialId: newReeflatId(), requestId: newReeflatId(),
          body: isSourceUrl(automatic) && automatic === sourceUrl ? '' : body, source: 'component', sourceUrl, assetIds,
        };
        outcome = await client.capture(attempt.current).catch(async error => {
          if (isRejected(error)) throw error;
          return client.captureOutcome(attempt.current!);
        });
      }
      if (outcome.status !== 'confirmed') {
        if (outcome.status === 'rejected') attempt.current = null;
        throw Error('Capture is unconfirmed');
      }
      attempt.current = null;
      setUncertain(false);
      setBody('');
      setUrlInput('');
      setShowSourceUrl(false);
      setAttachments([]);
      notify(translate(zh, "capsules.captured"), {tone: 'success'});
      onSaved();
    } catch (error) {
      if (isRejected(error)) attempt.current = null;
      setUncertain(Boolean(attempt.current));
      setError(attempt.current
        ? translate(zh, "capsules.captureUnconfirmedYourInputIsKept")
        : translate(zh, "capsules.captureIncompleteYourInputIsKept"));
    } finally {
      working.current = false;
      setBusy(false);
    }
  }

  return <form className="capsule-capture" data-expanded={expanded} aria-label={translate(zh, "capsules.quickCapture")}
    onFocus={() => setFocused(true)}
    onBlur={event => {if (!event.currentTarget.contains(event.relatedTarget)) setFocused(false);}}
    onCompositionStart={() => changeComposition(true)} onCompositionEnd={() => changeComposition(false)}
    onKeyDown={event => {
      if ((event.ctrlKey || event.metaKey) && event.key === 'Enter' && !event.nativeEvent.isComposing) {
        event.preventDefault(); void save();
      }
    }}
    onSubmit={event => {event.preventDefault(); void save();}}
    onDragOver={event => {if (!disabled && event.dataTransfer.types.includes('Files')) event.preventDefault();}}
    onDrop={event => {if (event.dataTransfer.files.length) {event.preventDefault(); addFiles([...event.dataTransfer.files]);}}}>
    <textarea value={body} disabled={disabled} rows={expanded ? 3 : 1}
      aria-label={translate(zh, "capsules.ideaOrExcerpt")} placeholder={translate(zh, "capsules.writeAnIdeaOrPasteAnExcerpt")}
      onChange={event => {setBody(event.target.value); setError('');}}
      onPaste={event => {if (event.clipboardData.files.length) {event.preventDefault(); addFiles([...event.clipboardData.files]);}}}/>
    {expanded && <>
      {showSourceUrl && <input type="url" value={urlInput} disabled={disabled} aria-label={translate(zh, "capsules.sourceUrl")}
        placeholder={translate(zh, "capsules.sourceUrl")} onChange={event => {setUrlInput(event.target.value); setError('');}}/>}
      {!!attachments.length && <ul className="capsule-files">
        {attachments.map(({file}, index) => <li key={index}>
          <span title={file.name}>{file.name}</span>
          <button type="button" data-rf-variant="ghost" data-rf-size="icon" disabled={disabled}
            aria-label={translate(zh, "capsules.remove") + file.name}
            onClick={() => setAttachments(current => current.filter((_, at) => at !== index))}><Icon name="reeflat-close"/></button>
        </li>)}
      </ul>}
      <div className="capsule-capture-actions">
        <button type="button" data-rf-variant="ghost" data-rf-size="icon" disabled={disabled}
          aria-label={translate(zh, "capsules.addAttachments")} title={translate(zh, "capsules.addAttachments")}
          onClick={() => picker.current?.click()}><Icon name="reeflat-files"/></button>
        <button type="button" data-rf-variant="ghost" data-rf-size="icon" disabled={disabled}
          aria-label={translate(zh, "capsules.sourceUrl")} title={translate(zh, "capsules.sourceUrl")}
          aria-expanded={showSourceUrl} onClick={() => setShowSourceUrl(value => !value)}><Icon name="reeflat-link"/></button>
        <kbd className="capsule-shortcut">{translate(zh, "capsules.captureShortcut")}</kbd>
        <button type="submit" data-rf-variant="primary" disabled={readOnly || busy || isComposing || !uncertain && (!hasInput || !valid)}>
          {uncertain ? translate(zh, "capsules.checkResult") : translate(zh, "capsules.capture")}
        </button>
      </div>
    </>}
    <input type="file" hidden multiple ref={picker} onChange={event => {
      addFiles([...event.target.files ?? []]); event.target.value = '';
    }}/>
    {!valid && <p role="status">
      {!fitsBody(body) ? translate(zh, "capsules.splitThisExcerptIntoShorterCaptures")
        : translate(zh, "capsules.enterAnHttpOrHttpsUrl")}
    </p>}
    {error && <p role="alert">{error}</p>}
  </form>;
}
