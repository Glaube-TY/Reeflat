import {translate} from '../i18n/messages.mts';
import {useEffect, useRef, useState} from 'react';
import {newReeflatId} from '@reeflat/contracts';
import {Editor} from '../../../packages/markdown/src/Editor';
import {confirm} from '../../../sdk/plugin/ui.js';
import {Icon} from '../../../sdk/plugin/icons-react.js';
import type {CaptureGuard} from './Capture';
import {isRejected, type CapsuleClient, type Locale, type Material, type Mode, type NoteOption, type NoteTarget, type Review, type Selection} from './client';
import {fitsBody, reviewBudget} from './limits';

export interface ReviewStart {
  items: Selection[];
  title: string;
  body: string;
  saved?: Review;
  originals?: Material[];
}

function TargetPicker({client, locale, chosen, onChoose, disabled, active}: {
  client: CapsuleClient; locale: Locale; chosen?: NoteOption; onChoose: (option: NoteOption | undefined) => void;
  disabled: boolean; active: boolean;
}) {
  const zh = locale === 'zh';
  const [query, setQuery] = useState('');
  const [page, setPage] = useState<{items: NoteOption[]; nextCursor: string | null}>();
  const [error, setError] = useState(false);
  const [paging, setPaging] = useState(false);
  const [retry, setRetry] = useState(0);
  const request = useRef<AbortController | null>(null);
  useEffect(() => {
    if (!active || chosen) return;
    const controller = new AbortController();
    setPage(undefined);
    setError(false);
    const timer = setTimeout(() => void client.noteTargets(query.trim(), controller.signal).then(
      value => {if (!controller.signal.aborted) setPage(value);},
      () => {if (!controller.signal.aborted) setError(true);},
    ), query ? 160 : 0);
    return () => {
      clearTimeout(timer);
      controller.abort();
      request.current?.abort();
    };
  }, [active, chosen, client, query, retry]);

  async function more() {
    if (!page?.nextCursor || request.current) return;
    const controller = new AbortController();
    request.current = controller;
    setPaging(true);
    try {
      const next = await client.noteTargets(query.trim(), controller.signal, page.nextCursor);
      if (!controller.signal.aborted) setPage({items: [...page.items, ...next.items], nextCursor: next.nextCursor});
    } catch {
      if (!controller.signal.aborted) setError(true);
    } finally {
      request.current = null;
      setPaging(false);
    }
  }

  if (chosen) return <div className="capsule-target">
    <span title={chosen.path}>{chosen.path}</span>
    <button type="button" data-rf-variant="text" disabled={disabled} onClick={() => onChoose(undefined)}>{translate(zh, "capsules.change")}</button>
  </div>;
  return <div className="capsule-target-picker">
    <input type="search" maxLength={160} value={query} disabled={disabled} onChange={event => setQuery(event.target.value)}
      placeholder={translate(zh, "capsules.findANote")} aria-label={translate(zh, "capsules.findANote")}/>
    {error ? <button type="button" data-rf-variant="text" onClick={() => setRetry(value => value + 1)}>
      {translate(zh, "capsules.retryLoadingNotes")}
    </button> : !page ? <p role="status">{translate(zh, "capsules.loadingNotes")}</p> :
      page.items.length === 0 ? <p role="status">{translate(zh, "capsules.noMatchingNotes")}</p> : <ul>
        {page.items.map(item => <li key={item.fileId}>
          <button type="button" data-rf-variant="text" disabled={disabled} title={item.path}
            onClick={() => onChoose(item)}>{item.path}</button>
        </li>)}
      </ul>}
    {!!page?.nextCursor && <button type="button" data-rf-variant="text" disabled={paging || disabled} onClick={() => void more()}>
      {translate(zh, "capsules.moreNotes")}
    </button>}
  </div>;
}

export function CapsuleReview({client, locale, initial, active, readOnly, guard, onArchived, onBack}: {
  client: CapsuleClient; locale: Locale; initial: ReviewStart; active: boolean; readOnly: boolean; guard: CaptureGuard;
  onArchived: () => void; onBack: () => void;
}) {
  const zh = locale === 'zh';
  const [saved, setSaved] = useState(initial.saved);
  const [mode, setMode] = useState<Mode>(initial.saved?.mode ?? 'new');
  const [title, setTitle] = useState(initial.title);
  const [body, setBody] = useState(initial.body);
  const [pickParent, setPickParent] = useState(Boolean(initial.saved?.parentId));
  const [target, setTarget] = useState<NoteOption>();
  const [basis, setBasis] = useState<NoteTarget>();
  const [busy, setBusy] = useState(false);
  const [composing, setComposing] = useState(false);
  const [error, setError] = useState('');
  const attempt = useRef<string | null>(initial.saved?.status === 'pending' ? initial.saved.reviewId : null);
  const working = useRef(false);
  const choosing = useRef(0);
  const pending = saved?.status === 'pending' || Boolean(attempt.current);
  const items = saved?.items ?? initial.items;
  const original = initial.saved;
  const [originals, setOriginals] = useState<Material[] | null | undefined>(initial.originals);
  const readingOriginals = useRef(false);
  const changed = body !== initial.body || title !== initial.title || mode !== (original?.mode ?? 'new') || Boolean(target);
  const disabled = readOnly || busy || pending;

  useEffect(() => {
    guard.current = async () => {
      if (working.current || composing || attempt.current && saved?.status !== 'pending') return false;
      return pending || !changed || confirm({
        label: translate(zh, "capsules.discardThisDraft"),
        message: translate(zh, "capsules.yourOriginalMaterialStaysInTheCapsule"),
        confirmLabel: translate(zh, "capsules.discardDraft"),
        cancelLabel: translate(zh, "capsules.keepEditing2"),
        tone: 'danger',
      });
    };
    return () => {guard.current = async () => true;};
  }, [changed, composing, guard, pending, saved, zh]);

  async function readOriginals() {
    if (readingOriginals.current) return;
    readingOriginals.current = true;
    setOriginals(undefined);
    try {
      setOriginals(await Promise.all(items.map(item => client.read(item.capsuleId))));
    } catch {
      setOriginals(null);
    } finally {
      readingOriginals.current = false;
    }
  }

  function show(result: Review | null) {
    if (!result) throw Error('Review is unconfirmed');
    setSaved(result);
    if (result.status === 'archived') {
      attempt.current = null;
      onArchived();
    } else if (result.status === 'rejected') {
      attempt.current = null;
      setError(result.failure === 'conflict'
        ? translate(zh, "capsules.theDestinationChangedChooseItAgainAndConfirm")
        : translate(zh, "capsules.theNoteCouldNotBeSavedCheckThe"));
      choose(undefined);
    } else {
      setError(translate(zh, "capsules.archiveUnconfirmedYourDraftIsSaved"));
    }
  }

  async function choose(option: NoteOption | undefined) {
    const request = ++choosing.current;
    setTarget(option);
    setBasis(undefined);
    if (!option || mode !== 'append') return;
    try {
      const checked = await client.noteTarget(option.fileId);
      if (request === choosing.current && checked.fileId === option.fileId) setBasis(checked);
    } catch {
      if (request === choosing.current) setError(translate(zh, "capsules.unableToReadTheNoteChooseItAgain"));
    }
  }

  const valid = mode === 'only' || fitsBody(body, reviewBudget) && Boolean(body.trim()) &&
    (mode === 'new' ? Boolean(title.trim()) && (!pickParent || Boolean(target)) : Boolean(basis));

  async function submit() {
    if (working.current || readOnly || composing || !attempt.current && !valid) return;
    working.current = true;
    setBusy(true);
    setError('');
    try {
      if (attempt.current) {
        show(await client.reconcile(attempt.current));
        return;
      }
      const reviewId = newReeflatId();
      attempt.current = reviewId;
      const result = await client.archive({
        reviewId, ...(saved?.status === 'rejected' ? {previousReviewId: saved.reviewId} : {}),
        mode, title, body: mode === 'only' ? '' : body, items: items.map(({capsuleId, revision}) => ({capsuleId, revision})),
        ...(mode === 'new' && target ? {parentId: target.fileId} : {}), ...(mode === 'append' ? basis : {}),
      }).catch(async cause => {
        const persisted = await client.review(reviewId).catch(() => null);
        if (persisted) return persisted;
        if (isRejected(cause)) attempt.current = null;
        throw cause;
      });
      show(result);
    } catch {
      setError(attempt.current
        ? translate(zh, "capsules.unableToConfirmCheckTheOriginalRequest")
        : translate(zh, "capsules.archiveIncompleteYourDraftIsKept"));
    } finally {
      working.current = false;
      setBusy(false);
    }
  }

  const modeLabels = {
    new: translate(zh, "capsules.newNote"),
    append: translate(zh, "capsules.appendToNote"),
    only: translate(zh, "capsules.archiveOnly"),
  };
  return <section className="capsule-review" aria-label={translate(zh, "capsules.organizeMaterial")}>
    <header className="capsule-toolbar capsule-side-header">
      <button type="button" data-rf-variant="ghost" data-rf-size="icon" disabled={busy} aria-label={translate(zh, "capsules.back")}
        onClick={() => void guard.current().then(allowed => {if (allowed) onBack();})}><Icon name="reeflat-chevron-left"/></button>
      <strong>{translate(zh, "capsules.organizeMaterial")}</strong>
      <span>{translate(zh, "capsules.items", [items.length])}</span>
    </header>
    <div className="capsule-side-body">
      <div className="capsule-choice" data-rf-ui="segmented" role="group" aria-label={translate(zh, "capsules.archiveDestination")}>
        {(['new', 'append', 'only'] as const).map(value => <button type="button"
          aria-pressed={mode === value} key={value} disabled={disabled || composing} onClick={() => {
            setMode(value); setError(''); void choose(undefined);
          }}>{modeLabels[value]}</button>)}
      </div>
      {mode === 'only' ? <>
        <p>{translate(zh, "capsules.archiveOnlyDescription")}</p>
        <ul className="capsule-review-items">{items.map(item => <li key={item.capsuleId}>{item.preview}</li>)}</ul>
      </> : <>
        <details className="capsule-review-originals" data-rf-ui="disclosure" data-rf-variant="text"
          onToggle={event => {if (event.currentTarget.open && !originals) void readOriginals();}}>
          <summary><Icon name="reeflat-chevron-right" size={14}/>{translate(zh, "capsules.viewOriginals", [items.length])}</summary>
          {originals === undefined && <p role="status">{translate(zh, "capsules.loading")}</p>}
          {originals === null && <p role="status">{translate(zh, "capsules.unableToReadTheOriginalMaterial")}{' '}
            <button type="button" data-rf-variant="text" onClick={() => void readOriginals()}>{translate(zh, "capsules.retry")}</button>
          </p>}
          <ul className="capsule-review-items">
            {originals ? originals.map(item => <li key={item.capsuleId}>
              <div className="capsule-original">{item.body || item.preview}</div>
              {item.sourceUrl && <small>{item.sourceUrl}</small>}
              {!!item.attachments.length && <small>{item.attachments.map(asset => asset.name).join(' · ')}</small>}
            </li>) : items.map(item => <li key={item.capsuleId}>{item.preview}</li>)}
          </ul>
        </details>
        {mode === 'new' && <input value={title} maxLength={160} disabled={disabled}
          aria-label={translate(zh, "capsules.noteTitle")} placeholder={translate(zh, "capsules.noteTitle")}
          onChange={event => setTitle(event.target.value)}/>}
        {!pending && mode === 'new' && <label className="capsule-destination">
          <input type="checkbox" checked={pickParent} disabled={disabled} onChange={event => {
            setPickParent(event.target.checked); if (!event.target.checked) void choose(undefined);
          }}/>{translate(zh, "capsules.chooseAParentNote")}</label>}
        {!pending && (mode === 'append' || pickParent) && <TargetPicker client={client} locale={locale} chosen={target}
          onChoose={option => void choose(option)} disabled={disabled} active={active}/>}
        <div className="capsule-draft">
          <Editor source={body} onChange={setBody} locale={locale} profile="compact" options={{mode: 'live', toolbar: false}}
            label={translate(zh, "capsules.reviewDraft")} readOnly={disabled} protectComposition onCompositionChange={setComposing}/>
        </div>
        {!fitsBody(body, reviewBudget) && <p role="status">{translate(zh, "capsules.shortenThisDraftOrFileItInParts")}</p>}
      </>}
    </div>
    <footer className="capsule-review-footer">
      {error && <p role="alert">{error}</p>}
      {pending && !error && <p role="status">{translate(zh, "capsules.draftSavedCheckItsResult")}</p>}
      <button type="button" data-rf-variant="primary" disabled={readOnly || busy || composing || !pending && !valid}
        onClick={() => void submit()}>
        {pending ? translate(zh, "capsules.checkResult") : mode === 'only'
          ? translate(zh, "capsules.confirmArchive") : translate(zh, "capsules.saveNoteAndArchive")}
      </button>
    </footer>
  </section>;
}
