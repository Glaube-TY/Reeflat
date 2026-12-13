import {translate} from '../../i18n/messages.mts';
import {useEffect, useMemo, useRef, useState} from 'react';
import {OperationError} from '@reeflat/contracts';
import {Icon} from '../../../../sdk/plugin/icons-react.js';
import {useAssistantNavigation} from '../../../../sdk/plugin/assistant-react';
import {SidebarResizeHandle} from '../../../../sdk/plugin/sidebar-react.js';
import {bindBackNavigation} from '../../../../sdk/plugin/gestures.js';
import {notify} from '../../../../sdk/plugin/ui.js';
import {Capture} from '../Capture';
import {CapsuleReview, type ReviewStart} from '../Review';
import {capsuleClient, type Capsule, type Material, type ViewProps} from '../client';
import {selectionLimit} from '../limits';
import '../view.css';

const allow = async () => true;
const sourceDomain = (url: string | null) => url?.replace(/^https?:\/\/([^/?#]+).*$/i, '$1');

export default function InspirationCapsules({invoke, locale, lifecycle, available, visible, readOnly, contentRevision, saveAttachment, returnFromDetail}: ViewProps & {returnFromDetail?:()=>Promise<void>}) {
  const root=useRef<HTMLElement>(null),directEntry=useRef<string|undefined>(undefined);
  const zh = locale === 'zh';
  const assistant=useAssistantNavigation();
  const client = useMemo(() => capsuleClient(invoke), [invoke]);
  const time = useMemo(() => {
    const language = zh ? 'zh-CN' : 'en';
    const parts = {month: 'long', day: 'numeric', hour: '2-digit', minute: '2-digit'} as const;
    return {current: new Intl.DateTimeFormat(language, parts), previous: new Intl.DateTimeFormat(language, {...parts, year: 'numeric'})};
  }, [zh]);
  const [query, setQuery] = useState('');
  const filterInput = useRef<HTMLInputElement>(null);
  const [archived, setArchived] = useState(false);
  const [page, setPage] = useState<{archived: boolean; items: Capsule[]; nextCursor: string | null}>();
  const [selecting, setSelecting] = useState(false);
  const [checked, setChecked] = useState<Capsule[]>([]);
  const [detail, setDetail] = useState<Material>();
  const [review, setReview] = useState<ReviewStart>();
  const [refresh, setRefresh] = useState(0);
  const [reading, setReading] = useState(false);
  const [paging, setPaging] = useState(false);
  const [error, setError] = useState('');
  const captureGuard = useRef(allow);
  const reviewGuard = useRef(allow);
  const detailsRequest = useRef(0);
  const nextPage = useRef<AbortController | null>(null);
  const savingFile = useRef(false);
  const rows = page?.archived === archived ? page.items : undefined;
  const canSelect = !archived && (selecting || rows?.some(item => !item.reviewId));
  const active = available && visible;
  const reset = () => setRefresh(value => value + 1);
  const sourceLabel = (source?: string) => source === 'component' ? translate(zh, "capsules.componentCapture")
    : source;
  const filter = query.trim().toLowerCase();
  const matches = filter ? rows?.filter(item =>
    [item.preview, item.source, sourceLabel(item.source), sourceDomain(item.sourceUrl), item.sourceTitle]
      .some(value => value?.toLowerCase().includes(filter))) : rows;
  const formatTime = (value: string) => {
    const date = new Date(value);
    return (date.getFullYear() === new Date().getFullYear() ? time.current : time.previous).format(date);
  };

  useEffect(() => lifecycle.beforeRetire(async () => await captureGuard.current() && await reviewGuard.current()), [lifecycle]);
  useEffect(() => {
    if (!active) return;
    let cancelled = false;
    void client.list(archived).then(value => {
      if (!cancelled) setPage({archived, ...value});
    }, () => {
      if (!cancelled) setError(translate(zh, "capsules.unableToLoadMaterial"));
    });
    return () => {cancelled = true; nextPage.current?.abort();};
  }, [active, archived, client, contentRevision, refresh, zh]);

  function changeTab(value: boolean) {
    if (review || archived === value) return;
    ++detailsRequest.current;
    setReading(false);
    setArchived(value);
    setDetail(undefined);
    setSelecting(false);
    setChecked([]);
    setError('');
  }

  async function more() {
    if (!page?.nextCursor || page.archived !== archived || nextPage.current) return;
    const controller = new AbortController();
    nextPage.current = controller;
    setPaging(true);
    try {
      const value = await client.list(archived, page.nextCursor);
      if (!controller.signal.aborted) setPage({archived, items: [...page.items, ...value.items], nextCursor: value.nextCursor});
    } catch (cause) {
      if (!controller.signal.aborted) {
        if (cause instanceof OperationError && cause.code === 'conflict') reset();
        else setError(translate(zh, "capsules.unableToLoadMoreMaterial"));
      }
    } finally {
      nextPage.current = null;
      setPaging(false);
    }
  }

  async function inspect(item: Pick<Capsule,'capsuleId'>) {
    const request = ++detailsRequest.current;
    setReading(true);
    setError('');
    try {
      const result = await client.read(item.capsuleId);
      if (request !== detailsRequest.current)return false;
      setDetail(result);return true;
    } catch {
      if (request === detailsRequest.current) setError(translate(zh, "capsules.unableToReadTheOriginalMaterial"));
    } finally {
      if (request === detailsRequest.current) setReading(false);
    }
  }

  const openDetail=useRef(inspect);
  openDetail.current=inspect;
  useEffect(()=>lifecycle.onDetail?.(async(operation,{id})=>{
    if(operation!=='open-source-capsule'||!await captureGuard.current()||!await reviewGuard.current()||!await openDetail.current({capsuleId:id}))throw Error('navigation_unavailable');
    directEntry.current=id;
    setReview(undefined);
  }),[lifecycle]);

  async function back(){
    if(review){if(await reviewGuard.current())setReview(undefined);return;}
    if(selecting){setSelecting(false);setChecked([]);return;}
    if(detail&&returnFromDetail&&directEntry.current===detail.capsuleId){await returnFromDetail().catch(()=>{});return;}
    ++detailsRequest.current;setReading(false);setDetail(undefined);
  }
  useEffect(()=>{
    if(root.current)return bindBackNavigation(root.current,back,()=>visible&&available&&!!(selecting||detail||review));
  },[visible,available,selecting,detail,review,returnFromDetail]);

  async function organize(items: Capsule[]) {
    if (readOnly || reading || !items.length) return;
    const request = ++detailsRequest.current;
    setReading(true);
    setError('');
    try {
      const first = items[0];
      if (first.reviewId) {
        const saved = await client.review(first.reviewId);
        if (!saved || saved.status === 'archived') throw Error('Review unavailable');
        if (request === detailsRequest.current) setReview({items: saved.items, title: saved.title, body: saved.body, saved});
        return;
      }
      const material = await Promise.all(items.map(item => client.read(item.capsuleId)));
      if (material.some(item => item.archivedAt || item.reviewId)) throw Error('Material changed');
      const body = material.map(item => [item.body.trim(), item.sourceUrl ? '<' + item.sourceUrl + '>' : '',
        item.attachments.length ? (translate(zh, "capsules.attachments")) + item.attachments.map(asset => asset.name).join('、') : '']
        .filter(Boolean).join('\n\n')).join('\n\n---\n\n');
      if (request === detailsRequest.current) setReview({items: material, title: '', body, originals: material});
    } catch {
      if (request === detailsRequest.current) {
        setError(translate(zh, "capsules.theMaterialChangedSelectItAgain"));
        setChecked([]);
        reset();
      }
    } finally {
      if (request === detailsRequest.current) setReading(false);
    }
  }

  async function openSource(item: Material) {
    if (!item.sourceUrl) return;
    try {await client.openLink(item.sourceUrl);}
    catch {notify(translate(zh, "capsules.unableToOpenTheSourcePage"), {tone: 'error'});}
  }

  async function openNote(item: Capsule) {
    try {await client.openNote(item.capsuleId);}
    catch (cause) {
      const missing = cause instanceof OperationError && ['plugin_ui_unavailable', 'not_found'].includes(cause.code);
      notify(missing ? translate(zh, "capsules.addTheMainNotesViewToOpenThe")
        : translate(zh, "capsules.unableToOpenTheDestinationNote"), {tone: 'error'});
    }
  }

  async function download(asset: Material['attachments'][number]) {
    if (savingFile.current) return;
    savingFile.current = true;
    try {
      const {bytes, mime} = await client.readAsset(asset.assetId);
      if (saveAttachment) await saveAttachment(asset.name, bytes);
      else {
        const url = URL.createObjectURL(new Blob([new Uint8Array(bytes)], {type: mime}));
        const link = document.createElement('a');
        link.href = url; link.download = asset.name; link.click();
        setTimeout(() => URL.revokeObjectURL(url), 2000);
      }
    } catch {
      notify(translate(zh, "capsules.unableToReadTheAttachment"), {tone: 'error'});
    } finally {
      savingFile.current = false;
    }
  }

  return <section ref={root} className="capsule-inbox" aria-label={translate(zh, "capsules.inspirationCapsule")}>
    <div className="capsule-layout" data-inspecting={Boolean(detail || review)}>
      <div className="capsule-list" inert={!!review}>
        <header className="capsule-toolbar capsule-list-header">
          <div data-rf-ui="segmented" role="group" aria-label={translate(zh, "capsules.materialStatus")}>
            <button type="button" aria-pressed={!archived} onClick={() => changeTab(false)}>{translate(zh, "capsules.inbox")}</button>
            <button type="button" aria-pressed={archived} onClick={() => changeTab(true)}>{translate(zh, "capsules.archived")}</button>
          </div>
          <div className="capsule-list-actions">
            <div className="capsule-filter">
              <Icon name="reeflat-search" size={14}/>
              <input ref={filterInput} type="search" value={query} maxLength={160} onChange={event => setQuery(event.target.value)}
                placeholder={translate(zh, "capsules.filterMaterial")} aria-label={translate(zh, "capsules.filterMaterial")}/>
              {query && <button type="button" data-rf-variant="ghost" data-rf-size="icon"
                aria-label={translate(zh, "capsules.clearFilter")} onClick={() => {setQuery(''); filterInput.current?.focus();}}>
                <Icon name="reeflat-close" size={14}/>
              </button>}
            </div>
            {canSelect && <button type="button" data-rf-variant="ghost" aria-pressed={selecting} disabled={!selecting && (readOnly || reading)}
              onClick={() => {
                setSelecting(!selecting);
                setChecked([]);
                setDetail(undefined);
              }}>
              {selecting ? translate(zh, "capsules.exitSelection") : translate(zh, "capsules.selectMultiple")}
            </button>}
          </div>
        </header>
        <div className="capsule-rows">
          <div className="capsule-column">
            <div hidden={archived || selecting}>
              <Capture client={client} locale={locale} readOnly={readOnly} guard={captureGuard} onSaved={reset}/>
            </div>
            {selecting && <div className="capsule-selection">
              <span role="status">{translate(zh, "capsules.selectedCount", [checked.length])}</span>
              <button type="button" data-rf-variant="text" disabled={!checked.length} onClick={() => setChecked([])}>
                {translate(zh, "capsules.clearSelection")}
              </button>
              <button type="button" disabled={!checked.length || reading || readOnly} data-rf-variant="primary" onClick={() => void organize(checked)}>
                {translate(zh, "capsules.mergeOrganize", [checked.length])}
              </button>
            </div>}
            {error && !detail && <p role="alert">{error} <button type="button" data-rf-variant="text" onClick={() => {setError(''); reset();}}>
              {translate(zh, "capsules.retry")}
            </button></p>}
            {!rows && !error && <p role="status">{translate(zh, "capsules.loading")}</p>}
            {matches?.length === 0 && <p data-rf-ui="empty" role="status">{filter
              ? translate(zh, "capsules.noFilterMatches")
              : archived ? translate(zh, "capsules.noArchivedMaterial") : translate(zh, "capsules.inboxIsEmpty")}</p>}
            {!!matches?.length && <ul className="capsule-grid" role="list"
              aria-label={archived ? translate(zh, "capsules.archivedMaterial") : translate(zh, "capsules.inboxMaterial")}>
              {matches.map(item => {
                const marked = checked.some(value => value.capsuleId === item.capsuleId);
                const source = item.source === 'component' ? undefined : item.source;
                const domain = sourceDomain(item.sourceUrl);
                const date = item.archivedAt ?? item.createdAt;
                const contents = <>
                  <span className="capsule-card-preview">{item.preview}</span>
                  {(source || domain || item.sourceTitle || item.attachmentCount > 0) && <small className="capsule-origin">
                    {source && <span title={source}>{source}</span>}
                    {(domain || item.sourceTitle) && <span title={item.sourceTitle ?? domain}>
                      <Icon name="reeflat-link" size={13}/>{domain || item.sourceTitle}
                    </span>}
                    {item.attachmentCount > 0 && <span><Icon name="reeflat-files" size={13}/>{translate(zh, "capsules.files", [item.attachmentCount])}</span>}
                  </small>}
                </>;
                return <li className="capsule-card" key={item.capsuleId} data-selected={selecting ? marked : detail?.capsuleId === item.capsuleId}>
                  {selecting ? <label className="capsule-card-content">
                    <input type="checkbox" className="capsule-card-check" checked={marked}
                      aria-label={item.preview} disabled={readOnly || Boolean(item.reviewId) || !marked && checked.length >= selectionLimit}
                      onChange={event => {
                        const selected = event.target.checked;
                        setChecked(current => !selected ? current.filter(value => value.capsuleId !== item.capsuleId)
                          : current.length < selectionLimit ? [...current, item] : current);
                      }}/>
                    {contents}
                  </label> : <button type="button" data-rf-variant="ghost" className="capsule-card-content"
                    title={item.preview} onClick={() => void inspect(item)}>{contents}</button>}
                  <footer className="capsule-card-footer">
                    <time dateTime={date}>{formatTime(date)}</time>
                    {!selecting && !archived && <button type="button" className="capsule-card-action" data-rf-variant="text" data-rf-size="sm"
                      data-resume={Boolean(item.reviewId)} disabled={readOnly || reading} onClick={() => {setDetail(undefined); void organize([item]);}}>
                      {item.reviewId ? translate(zh, "capsules.resume") : translate(zh, "capsules.organize")}
                    </button>}
                    {archived && item.noteId && <button type="button" data-rf-variant="text" data-rf-size="sm"
                      disabled={readOnly} onClick={() => void openNote(item)}>{translate(zh, "capsules.openNote")}</button>}
                  </footer>
                </li>;
              })}
            </ul>}
            {page?.archived === archived && page.nextCursor && <button type="button" data-rf-variant="text" disabled={paging}
              onClick={() => void more()}>{translate(zh, "capsules.moreMaterial")}</button>}
          </div>
        </div>
      </div>
      {(detail || review) && <div className="capsule-side">
        {review ? <CapsuleReview client={client} locale={locale} initial={review} active={active} readOnly={readOnly} guard={reviewGuard}
          onBack={() => setReview(undefined)} onArchived={() => {
            setReview(undefined); setDetail(undefined); setSelecting(false); setChecked([]); setArchived(true); reset();
            notify(translate(zh, "capsules.archived"), {tone: 'success'});
          }}/> : detail && <section className="capsule-detail" aria-label={translate(zh, "capsules.originalMaterial")}>
          <header className="capsule-toolbar capsule-side-header">
            <button type="button" data-rf-variant="ghost" data-rf-size="icon" aria-label={translate(zh, "capsules.back")}
              onClick={()=>void back()}><Icon name="reeflat-chevron-left"/></button>
            <strong>{translate(zh, "capsules.originalMaterial")}</strong>
            {assistant && <button type="button" data-rf-variant="ghost" data-rf-size="icon" aria-label={translate(zh, "capsules.shareWithAssistant")}
              title={translate(zh, "capsules.shareWithAssistant")}
              onClick={() => assistant.share({pluginKey: 'capsules', entityId: detail.capsuleId,
                title: (detail.preview || detail.sourceTitle || translate(zh, "capsules.inspirationCapsule")).slice(0, 80)})}>
              <Icon name="reeflat-assistant"/>
            </button>}
            {!detail.archivedAt && <button type="button" data-rf-variant="primary" disabled={readOnly || reading} onClick={() => void organize([detail])}>
              {detail.reviewId ? translate(zh, "capsules.viewDraft") : translate(zh, "capsules.organize")}
            </button>}
            {detail.archivedAt && detail.noteId && <button type="button" data-rf-variant="primary" disabled={readOnly} onClick={() => void openNote(detail)}>
              {translate(zh, "capsules.openNote")}</button>}
          </header>
          <div className="capsule-side-body">
            {error && <p role="alert">{error}</p>}
            <div className="capsule-detail-origin">
              <time dateTime={detail.createdAt}>{formatTime(detail.createdAt)}</time>
              {detail.source && <span>{sourceLabel(detail.source)}</span>}
            </div>
            {detail.sourceUrl && <button type="button" data-rf-variant="text" className="capsule-source" title={detail.sourceUrl}
              onClick={() => void openSource(detail)}><Icon name="reeflat-link"/><span>{detail.sourceTitle || detail.sourceUrl}</span></button>}
            {detail.body && <div className="capsule-original">{detail.body}</div>}
            {!!detail.attachments.length && <ul className="capsule-files">
              {detail.attachments.map(asset => <li key={asset.assetId}>
                <button type="button" data-rf-variant="text" onClick={() => void download(asset)} title={asset.name}>
                  <Icon name="reeflat-files"/><span>{asset.name}</span></button>
              </li>)}
            </ul>}
          </div>
        </section>}
        <SidebarResizeHandle name="capsules-sidebar" edge="start" label={translate(zh, "capsules.resizeWorkspace")} min={340} max={560}/>
      </div>}
    </div>
  </section>;
}
