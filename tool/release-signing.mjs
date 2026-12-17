import {selectUpdateKey,windowsTrust} from './release-trust.mjs';
import {execFileSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {mkdir,readFile,realpath,stat,writeFile} from 'node:fs/promises';
import {homedir} from 'node:os';
import {isAbsolute,join,relative,sep} from 'node:path';
import {fileURLToPath} from 'node:url';
import {tauriBuildEnvironment} from './build-desktop.mjs';
import {releaseAssetNames} from './release-version.mjs';

const root=fileURLToPath(new URL('../',import.meta.url));
const signingDirectory=join(homedir(),'.reeflat-release-keys');
const androidCertificate='2308afeadb76cd49f297d5a3e481fab76436f2a883cfe248976cce0c46fcffd3';
const alias='reeflat-release';

function buildEnvironment(){
 const environment={...process.env};
 for(const key of ['TAURI_SIGNING_PRIVATE_KEY','TAURI_SIGNING_PRIVATE_KEY_PASSWORD','REEFLAT_ANDROID_KEYSTORE',
  'REEFLAT_ANDROID_KEY_ALIAS','REEFLAT_ANDROID_STORE_PASSWORD','REEFLAT_ANDROID_KEY_PASSWORD',
  'R2_ENDPOINT','R2_BUCKET','R2_ACCESS_KEY_ID','R2_SECRET_ACCESS_KEY','GH_TOKEN','GITHUB_TOKEN']){
  delete environment[key];
 }
 return environment;
}

function command(label,file,args,env=process.env){
 try{
  return execFileSync(file,args,{cwd:root,env,windowsHide:true,stdio:['ignore','pipe','pipe'],maxBuffer:16*1024*1024});
 }catch{
  throw Error(label+' failed');
 }
}

export async function releaseSigning(){
 if(process.platform!=='win32')throw Error('Use Windows to build the two signed release packages');
 const directory=await realpath(signingDirectory);
 const workspace=await realpath(root);
 const location=relative(workspace,directory);
 if(!isAbsolute(location)&&!location.startsWith('..'+sep))throw Error('Use the protected signing directory outside the repository');
 const trustedFile=async name=>{
  const path=await realpath(join(directory,name));
  const fromDirectory=relative(directory,path);
  if(fromDirectory!==name||!(await stat(path)).isFile())throw Error('Invalid signing file: '+name);
  return path;
 };
 const password=async name=>{
  const value=(await readFile(await trustedFile(name),'utf8')).trim();
  if(!value||value.includes('\0'))throw Error('Signing password file is empty or invalid');
  return value;
 };
 const desktop=JSON.parse(await readFile(join(root,'apps/desktop/src-tauri/tauri.conf.json'),'utf8'));
 const selected=selectUpdateKey(windowsTrust,process.env.REEFLAT_WINDOWS_SIGNING_KEY_ID);
 const publicKey=selected.publicKey;
 if(selected.keyId===windowsTrust.legacyKeyId&&desktop.plugins.updater.pubkey!==publicKey)throw Error('Legacy updater configuration differs from trust policy');
 const existingKey=(await readFile(await trustedFile('windows-release.key.pub'),'utf8')).trim();
 if(existingKey!==publicKey)throw Error('Minisign public key differs from the updater key');
 const windows={TAURI_SIGNING_PRIVATE_KEY:await trustedFile('windows-release.key'),
  TAURI_SIGNING_PRIVATE_KEY_PASSWORD:await password('windows-release.password')};
 const android={REEFLAT_ANDROID_KEYSTORE:await trustedFile('android-release.jks'),
  REEFLAT_ANDROID_KEY_ALIAS:alias,REEFLAT_ANDROID_STORE_PASSWORD:await password('android-store.password'),
  REEFLAT_ANDROID_KEY_PASSWORD:await password('android-key.password')};
 const sdk=process.env.ANDROID_HOME??process.env.ANDROID_SDK_ROOT;
 const gradle=process.env.GRADLE_HOME;
 const jdk=process.env.JAVA_HOME??join(root,'.tooling/platform/jdk-21/jdk-21.0.13+9');
 if(!sdk||!gradle)throw Error('Set ANDROID_HOME and GRADLE_HOME before running release');
 const java=join(jdk,'bin/java.exe');
 const apksigner=join(sdk,'build-tools/36.0.0/lib/apksigner.jar');
 const tools=JSON.parse(await readFile(join(root,'tool/platform-toolchain.json'),'utf8'));
 if(process.versions.node!==tools.node)throw Error('Use Node '+tools.node);
 const rustEnvironment=tauriBuildEnvironment(join(root,'build/.work/tauri'));
 const rustc=join(homedir(),'.cargo/bin/rustc.exe');
 if(!command('Rust toolchain',rustc,['--version'],rustEnvironment).toString('utf8').startsWith('rustc '+tools.rust+' ')){
  throw Error('Use Rust '+tools.rust);
 }
 const boundaries=await Promise.all([java,apksigner,join(gradle,'bin/gradle.bat'),
  join(root,'.tooling/platform/npm-'+tools.npm,'node_modules/npm/bin/npm-cli.js'),
  join(root,'.tooling/platform/go-'+tools.go,'go/bin/go.exe'),
  join(process.env.ANDROID_NDK_HOME??join(root,'.tooling/platform/ndk-r30/android-ndk-r30'),'source.properties')].map(path=>stat(path)));
 if(boundaries.some(metadata=>!metadata.isFile()))throw Error('Release toolchain is incomplete');
 const certificate=command('Android signing certificate',join(jdk,'bin/keytool.exe'),
  ['-exportcert','-alias',alias,'-keystore',android.REEFLAT_ANDROID_KEYSTORE,'-storepass:env','REEFLAT_ANDROID_STORE_PASSWORD'],
  {...buildEnvironment(),REEFLAT_ANDROID_STORE_PASSWORD:android.REEFLAT_ANDROID_STORE_PASSWORD});
 if(createHash('sha256').update(certificate).digest('hex')!==androidCertificate)throw Error('Android release certificate differs from the public signing identity');
 return {publicKey,keyId:selected.keyId,windows,android,java,apksigner,r2File:await trustedFile('r2.env')};
}

export function buildReleasePackages(signing){
 for(const [target,credentials] of [['windows',signing.windows],['android',signing.android]]){
  console.log('Building signed '+target+' release…');
  command(target+' release build',process.execPath,['tool/build-'+target+'.mjs','--release'],{...buildEnvironment(),...credentials});
 }
}

export async function verifyReleaseSignatures(directory,version,signing){
 const names=releaseAssetNames(version);
 const work=join(process.env.AGENT_TASK_TMP??join(root,'build/release-staging'),'release-verifier');
 await mkdir(work,{recursive:true});
 const signaturePath=join(work,'signature.txt');
 await writeFile(signaturePath,Buffer.from((await readFile(join(directory,names.signature),'utf8')).trim(),'base64'));
 const env=tauriBuildEnvironment(work);
 env.CARGO_HOME=process.env.CARGO_HOME??join(homedir(),'.cargo');
 const cargo=join(homedir(),'.cargo/bin/cargo.exe');
 command('Minisign installer and signed version verification',cargo,
  ['run','--quiet','--locked','--manifest-path','tool/release-verify/Cargo.toml','--',
   join(directory,names.setup),version,signing.keyId,signaturePath],env);
 const report=command('APK signature verification',signing.java,
  ['-jar',signing.apksigner,'verify','--print-certs',join(directory,names.apk)]).toString('utf8');
 const certificates=[...report.matchAll(/certificate SHA-256 digest: ([a-f0-9]{64})/gi)];
 if(certificates.length!==1||certificates[0][1].toLowerCase()!==androidCertificate)throw Error('APK certificate differs from the release identity');
 console.log('Verified Minisign version binding and Android release certificate');
}
