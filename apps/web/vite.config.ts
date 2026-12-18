import { execFileSync } from 'node:child_process';
import { readFileSync,readdirSync } from 'node:fs';
import appVersion from '../../tool/app-version.json' with {type:'json'};
import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';
// @ts-expect-error Shared Node build helper.
import {readAPIDocs} from '../../tool/api-docs.mjs';
// @ts-expect-error Shared Node build helper.
import {accountService} from '../../tool/account-service.mjs';

function applicationBuildInfo(){
  const configured=process.env.REEFLAT_BUILD_REVISION;
  let revision=configured||'';
  if(revision&&!/^[a-f0-9]{40}$/.test(revision))throw Error('Invalid Reeflat build revision');
  if(!revision){
    try{revision=execFileSync('git',['rev-parse','HEAD'],{encoding:'utf8',stdio:['ignore','pipe','ignore']}).trim();}
    catch{}
  }
  const {go}=JSON.parse(readFileSync(new URL('../../tool/platform-toolchain.json',import.meta.url),'utf8')) as {go:string};
  return JSON.stringify({version:appVersion.version,channel:appVersion.channel,commit:/^[a-f0-9]{40}$/.test(revision)?revision.slice(0,12):null,kernel:'go'+go});
}

export default defineConfig({
  plugins: [react(),{name:'reeflat-account-frame-policy',transformIndexHtml(html){return html.replace("frame-src 'self'", `frame-src 'self' https://open.weixin.qq.com/connect/qrconnect ${accountService}/browser/wechat/frame-callback`);}},
    {name:'reeflat-api-docs',async generateBundle(){for(const [name,source]of await readAPIDocs())this.emitFile({type:'asset',fileName:'api/docs/'+name,source});}},
    {name:'reeflat-build-info',generateBundle(){this.emitFile({type:'asset',fileName:'build-info.json',source:applicationBuildInfo()});}},
    {name:'reeflat-licenses',generateBundle(){
      const licenses=['LICENSE','sdk/plugin/LICENSE','sdk/theme/LICENSE','sdk/plugin/THIRD_PARTY_NOTICES.txt','themes/kestrel-web/icons/LICENSE','plugins/notes/THIRD_PARTY_NOTICES.txt','plugins/tasks/THIRD_PARTY_NOTICES.txt',
        'sdk/plugin/EMOJI_LICENSES.txt','sdk/plugin/RESOURCE_LICENSES.txt','kernel/runner/assets/LICENSE.fastSchema',
        'kernel/runner/assets/LICENSE.quickjs','kernel/THIRD_PARTY_NOTICES.txt'];
      const files=readdirSync(new URL('./public/licenses/',import.meta.url));
      for(const resource of licenses){
        const file=resource.replaceAll('/','-');
        this.emitFile({type:'asset',fileName:'licenses/'+file,source:readFileSync(new URL('../../'+resource,import.meta.url))});
        files.push(file);
      }
      this.emitFile({type:'asset',fileName:'licenses/index.json',source:JSON.stringify(files.sort())});
    }},
    {name:'reeflat-webview-css',generateBundle: {order:'post',handler(_,bundle){
      for(const entry of Object.values(bundle)){
        if(entry.type==='asset'&&entry.fileName.endsWith('.css')&&/\blight-dark\(/i.test(String(entry.source)))this.error(entry.fileName+' requires Chromium 123 colors');
      }
    }}}],
  base: './',
  build: { outDir: 'build', emptyOutDir: true, sourcemap: false, cssTarget: 'chrome114',
    rolldownOptions: { input: { workbench: 'index.html' } } },
});
