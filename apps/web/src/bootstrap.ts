import {translate} from '../../../packages/i18n/messages.mts';
import '../../../themes/kestrel-web/theme.css';
import './startup.css';
import './browser-host';
import {mountWindowChrome} from './window-chrome';
import {initializeLanguage} from './language';
import {tauriCall,tauriHost} from './tauri-host';
const languageReady=initializeLanguage();
const initialSpace=window.reeflat?.dataSpaces?.state().catch(()=>undefined);
const openingMessage=document.querySelector('[data-rf-part=startup] [role=status]');
const localizeOpening=()=>{if(openingMessage)openingMessage.textContent=translate(undefined, 'workbench.opening2');};
localizeOpening();
void languageReady.then(localizeOpening);
mountWindowChrome();
if(tauriHost)void tauriCall('lifecycle.ready');

performance.mark('reeflat:boot');
const start=()=>{
 performance.mark('reeflat:app-import-start');
 void import('./main').then(async({mountWorkbench})=>{
  performance.mark('reeflat:app-imported');
  await languageReady;
  await mountWorkbench(initialSpace);
 }).catch(()=>{
  performance.mark('reeflat:app-import-failed');
  const screen=document.querySelector<HTMLElement>('[data-rf-part=startup]');
  if(!screen)return;
  screen.setAttribute('aria-busy','false');
  screen.querySelector('[data-rf-ui=spinner]')?.remove();
  const message=screen.querySelector('p');
  if(message){message.setAttribute('role','alert');message.textContent=translate(undefined, "workbench.unableToLoadTheInterfacePleaseRetry");}
  const retry=document.createElement('button');
  retry.type='button';retry.dataset.rfVariant='text';retry.textContent=translate(undefined, "workbench.retry");retry.addEventListener('click',()=>location.reload());screen.append(retry);
 });
};
// Let the lightweight opening screen paint before evaluating the workbench.
requestAnimationFrame(()=>setTimeout(start,0));
