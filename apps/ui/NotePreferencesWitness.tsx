import {FormOutlet} from "./FormRequests";
import {cleanup,host,mount,signal,Text,View,type ViewRef} from "nsh";
import {createNotesClient,type NotesSettingsSnapshot} from "../../plugins/notes/src/client";
import {noteDefaults} from "../../plugins/notes/src/preferences";
import {notePreferences,noteSettings} from "../../plugins/notes/src/Settings";
import {NotesSidebar} from "../../plugins/notes/src/Sidebar";
import {Editor,type MarkdownHandle} from "./markdown/Editor";
import {Button} from "./ShellControls";

function Witness(){
 const source=signal("A"),report=signal(""),revision=signal(0);
 const root={fileId:"01000000-0000-7000-8000-000000000001",title:"一级目录",revision:1,parentId:null,icon:null,updated:"2026-01-01",tags:[]};
 const child={...root,fileId:"01000000-0000-7000-8000-000000000002",parentId:root.fileId,title:"当前文档"};
 const tagsRead=signal(0);
 let saved:NotesSettingsSnapshot={revision:0,requestId:null,values:noteDefaults};
 const api=createNotesClient(async(operation,input)=>{
  const lookup=input as {kind?:string;parentId?:string};
  if(operation==="list-children"){
   const items=lookup.parentId===null?[root]:lookup.parentId===root.fileId?[child]:[{...root,fileId:"01000000-0000-7000-8000-000000000003",title:"下一级",parentId:child.fileId}];
   return {items,totalCount:1,nextCursor:null};
  }
  if(operation==="workspace"&&lookup.kind==="path")return {items:[root,child],totalCount:2,nextCursor:null};
  if(operation==="workspace"&&lookup.kind==="tags"){
   tagsRead.set(tagsRead()+1);
   return {items:[{name:"观测",count:27}],totalCount:1,nextCursor:null};
  }
  if(operation==="settings-read")return saved;
  if(operation!=="settings-write")throw Error(operation);
  const next=input as NotesSettingsSnapshot;
  if(next.revision!==saved.revision)throw Error("conflict");
  saved={...next,revision:saved.revision+1};revision.set(saved.revision);return saved;
 });
 const prefs=notePreferences(api,()=>"ready");
 if(host.params?.sidebar)return <View class="flex-1">
  <Text>{"版本 "+revision()+" 查询 "+tagsRead()}</Text>
  <NotesSidebar api={api} locale="zh" touch={false} single={false} version="active" visible preferences={prefs} id={child.fileId}
   disabled={false} importing={false} importError="" importNote={async()=>{}} imported={false} openImported={()=>{}}
   bind={()=>{}} outline={()=><View/>} query={()=>{}} fold={()=>{}} create={()=>{}} addTag={()=>{}} back={()=>{}}
   select={()=>{}} first={()=>{}} menu={async()=>{}}/>
  <FormOutlet/>
 </View>;
 let origin:ViewRef,editor:MarkdownHandle,mounts=0,writes=0;
 cleanup(host.on("focus",()=>editor.navigate(source().length)));
 cleanup(host.on("report",()=>{
  const parents=[undefined,null,"child"].map(id=>prefs.parent(id,"sibling")??"root");
  report.set([mounts,writes,...editor.position(),...parents].join("|"));
 }));
 return <View class="flex-1">
  <Button label="偏好" bind={node=>origin=node} press={()=>noteSettings(origin,prefs,"zh",false)}/>
  <Text>{report()}</Text><Text>{"版本 "+revision()}</Text>
  <Editor bind={actions=>{editor=actions;mounts++;}} resetToken="first" label="正文" options={{mode:"source"}}
   fontSize={prefs.typography().fontSize} lineHeight={prefs.typography().lineHeight} readingInset={prefs.typography().readingWidth===600?120:30}
   source={source()} onChange={next=>{source.set(next);writes++;}} countEnabled={prefs.values().show_char_count}
   count={count=><View><Text>双链 · 已保存</Text>{prefs.values().show_char_count&&<Text>{"字符 "+count}</Text>}</View>}/>
  <FormOutlet/>
 </View>;
}
mount(Witness);
