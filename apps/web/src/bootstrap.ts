import {translate} from '../../../packages/i18n/messages.mts';
import '../../../themes/kestrel-web/theme.css';
import './startup.css';
import './browser-host';
import {mountWindowChrome} from './window-chrome';
import {initializeLanguage} from './language';
import {startupFailed} from './startup-host';
const languageReady=initializeLanguage();
const initialSpace=window.reeflat?.dataSpaces?.state().catch(()=>undefined);
const openingMessage=document.querySelector('[data-rf-part=startup] [role=status]');
const localizeOpening=()=>{if(openingMessage)openingMessage.textContent=translate(undefined, 'workbench.opening2');};
localizeOpening();
void languageReady.then(localizeOpening);
mountWindowChrome();

performance.mark('reeflat:boot');
const start=()=>{
 performance.mark('reeflat:app-import-start');
 void import('./main').then(async({mountWorkbench})=>{
  performance.mark('reeflat:app-imported');
  await languageReady;
  await mountWorkbench(initialSpace);
 }).catch(()=>{
  performance.mark('reeflat:app-import-failed');
  startupFailed();
 });
};
start();
