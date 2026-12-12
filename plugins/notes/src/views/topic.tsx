import {translate} from '../../i18n/messages.mts';
import {useId,useRef,useState} from 'react';
import {DialogTrigger,type DialogControl} from '../../../../sdk/plugin/dialog-react';
import {Icon} from '../../../../sdk/plugin/icons-react';
import {DatedNotes,defaults,readPreferences,type RecentPreferences,type TopicFilters} from './recent';
import {useNoteListPreferences,type NoteSummaryProps} from '../summary-options';

const topicDefaults={...defaults,folder:'',keyword:'',tag:''};
type TopicPreferences=RecentPreferences&TopicFilters;
function readTopicPreferences(value:unknown):TopicPreferences{
 const preferences=readPreferences(value) as TopicPreferences;
 if(typeof preferences.folder!=='string'||typeof preferences.keyword!=='string'||typeof preferences.tag!=='string')throw Error('Invalid topic preferences');
 return preferences;
}

function cleanFilters({folder='',keyword='',tag=''}:Partial<TopicFilters>){
 return {
  folder:folder.trim().replaceAll('\\','/').replace(/\/$/,''),
  keyword:keyword.trim(),
  tag:tag.trim().replace(/^#/,'').trim(),
 };
}

export default function TopicNotes(props:NoteSummaryProps){
 if(props.openPrimary)return <DatedNotes {...props} preferences={defaults} disabled filters={cleanFilters(props.options??{})}/>;
 return <DesktopTopic {...props}/>;
}

function DesktopTopic(props:NoteSummaryProps){
 const zh=props.locale==='zh',id=useId(),label=translate(zh, "notes.filters");
 const settings=useNoteListPreferences(props,'topic',topicDefaults,readTopicPreferences);
 const dialog=useRef<DialogControl|null>(null),composing=useRef(false);
 const draft=useRef<TopicFilters|null>(null),attempted=useRef<TopicFilters|null>(null);
 const flight=useRef<Promise<void>|null>(null);
 const [input,setInput]=useState<TopicFilters|null>(null),[failed,setFailed]=useState(false);
 const filters=settings.preferences??topicDefaults,fields=input??filters;

 function save(){
  const editing=draft.current;
  if(composing.current||!editing||attempted.current===editing)return flight.current;
  if(flight.current)return flight.current;
  attempted.current=editing;
  const cleaned=cleanFilters(editing);
  flight.current=settings.choose(cleaned,async()=>true).then(saved=>{
   if(draft.current!==editing)return;
   setFailed(!saved);
   if(saved){draft.current=null;setInput(null);}
  }).finally(()=>{flight.current=null;});
  return flight.current;
 }

 const filterFields=[
  ['folder',translate(zh, "notes.folderIncludingSubfolders"),translate(zh, "notes.projectsResearch"),507],
  ['tag',translate(zh, "notes.tag"),translate(zh, "notes.example"),64],
  ['keyword',translate(zh, "notes.titleKeyword"),translate(zh, "notes.weeklyReport"),160],
 ] as const;
 const active=[filters.folder,filters.tag&&'#'+filters.tag,filters.keyword].filter(Boolean).join(' · ');
 const controls=<DialogTrigger control={dialog} label={label} size="sm" disabled={settings.disabled}
  options={{position:'anchor',width:320,beforeClose:async reason=>{
   if(reason==='programmatic')return;
   await flight.current;
   await save();
  }}}
  content={<form style={{display:'grid',gap:'calc(var(--rf-space) * 3)'}} onSubmit={event=>event.preventDefault()}>
   {filterFields.map(([key,caption,hint,maximum])=><div data-rf-ui="field" key={key}>
    <label htmlFor={id+key}>{caption}</label>
    <input id={id+key} value={fields[key]} placeholder={hint} maxLength={maximum} autoComplete="off"
     readOnly={props.readOnly} onChange={event=>{
      const next={folder:fields.folder,tag:fields.tag,keyword:fields.keyword,[key]:event.currentTarget.value};
      draft.current=next;setInput(next);setFailed(false);
     }} onCompositionStart={()=>{composing.current=true;}} onCompositionEnd={()=>{composing.current=false;}}
     onBlur={()=>{void save();}} onKeyDown={event=>{
      if(event.key==='Enter'&&!event.nativeEvent.isComposing){event.preventDefault();void save();}
     }}/>
   </div>)}
   {failed&&<p data-rf-ui="error" role="status">{translate(zh, "notes.filtersWereNotSavedCheckTheValues")}</p>}
  </form>}><Icon name="reeflat-filter"/><span data-rf-part="summary-filter" title={active||undefined}>{active||label}</span></DialogTrigger>;
 return <DatedNotes {...props} {...settings} filters={filters} controls={controls} openFilters={()=>dialog.current?.open()}/>;
}
