import {translate} from '../../../packages/i18n/messages.mts';
import {createIcon,setIcon} from '../../../sdk/plugin/icons.js';
import {layerContainer,notify,observeLayers} from '../../../sdk/plugin/ui.js';
import type {WindowChromeState} from './native';
import './window-chrome.css';

export function mountWindowChrome(){
 const controls=window.reeflat?.windowControls;
 if(!controls)return;
 const bar=document.createElement('div'),brand=document.createElement('span'),title=document.createElement('span'),tools=document.createElement('div'),actions=document.createElement('div');
 bar.dataset.rfPart='window-titlebar';bar.setAttribute('role','banner');bar.setAttribute('popover','manual');
 brand.dataset.rfPart='window-brand';brand.append(createIcon('reeflat-logo',{defaultOnly:true}),title);
 tools.dataset.rfPart='titlebar-actions';actions.dataset.rfPart='window-controls';bar.append(brand,tools,actions);
 if(controls.drag)bar.addEventListener('mousedown',event=>{
  if(event.button!==0||!(event.target instanceof Element)||event.target.closest('[data-rf-part=titlebar-actions],[data-rf-part=window-controls]'))return;
  event.preventDefault();
  void (event.detail===2?controls.action('toggle-maximize'):controls.drag?.());
 });
 const buttons=new Map<string,HTMLButtonElement>();
 for(const [action,icon]of [['minimize','reeflat-minus'],['toggle-maximize','reeflat-window-maximize'],['close','reeflat-close']] as const){
  const button=document.createElement('button');button.type='button';button.dataset.windowAction=action;button.append(createIcon(icon));
  button.addEventListener('click',()=>{void controls.action(action).then(reply=>{if(!reply.ok)throw Error('window_unavailable');}).catch(()=>notify(translate(document.documentElement.lang, "workbench.unableToControlThisWindowPleaseRetry"),{tone:'error',key:'window-control'}));});
  actions.append(button);buttons.set(action,button);
 }
 let state:WindowChromeState={title:document.title,maximized:false,fullscreen:false,focused:document.hasFocus()},changed=false;
 const labels=()=>{
  const zh=!document.documentElement.lang.startsWith('en');
  bar.setAttribute('aria-label',translate(zh, "workbench.windowTitleBar"));
  for(const [action,label]of [['minimize',translate(zh, "workbench.minimize")],['toggle-maximize',state.maximized?(translate(zh, "workbench.restore")):(translate(zh, "workbench.maximize"))],['close',translate(zh, "workbench.closeWindow")]]){
   const button=buttons.get(action)!;button.setAttribute('aria-label',label);button.title=label;
  }
 };
 const place=()=>{
  const parent=layerContainer();if(bar.parentElement!==parent)parent.append(bar);
  if(bar.matches(':popover-open'))bar.hidePopover();
  if(!state.fullscreen)bar.showPopover();
 };
 const update=(next:WindowChromeState)=>{
  state=next;document.documentElement.dataset.rfWindow=state.fullscreen?'fullscreen':'normal';
  bar.dataset.focused=String(state.focused);title.textContent=state.title;title.title=state.title;
  setIcon(buttons.get('toggle-maximize')!,state.maximized?'reeflat-window-restore':'reeflat-window-maximize');labels();place();
 };
 update(state);
 const off=controls.onState(next=>{changed=true;update(next);}),offLayers=observeLayers(place);
 void controls.state().then(reply=>{if(!changed&&reply.ok&&reply.result)update(reply.result);}).catch(()=>{});
 const language=new MutationObserver(labels);language.observe(document.documentElement,{attributes:true,attributeFilter:['lang']});
 window.addEventListener('pagehide',()=>{off();offLayers();language.disconnect();bar.remove();delete document.documentElement.dataset.rfWindow;},{once:true});
}
