'use strict';
const path = require('node:path');
const fs = require('node:fs');
const crypto = require('node:crypto');
const {execFile} = require('node:child_process');
const {promisify} = require('node:util');
const {PROVIDERS} = require('./component-definitions');
const pe = require('./pe');
const packs = require('./runtime-catalog.json').packs;
const opti = require('./optiscaler-0100.json');
const companion = require('./optiscaler-0997.json').streamline;
const hash = value => crypto.createHash('sha256').update(value).digest('hex');
const digestPattern = /^[a-f0-9]{64}$/;
// Shared pin data only. A release needs to pass the same layout, ABI,
// marker and signature checks in both desktop implementations.
const {rules:contracts,reasons}=require('./component-patch-rules.json');
function contract({name,streamlineVersion,...rest}) {
  const rule={...rest,name:new RegExp(name)};
  if (streamlineVersion) {
    const engine=require('./engine-packages').byVersion('mfg-universal',streamlineVersion);
    rule.companions=Object.freeze(engine.streamlineFiles.map(({name,size,sha256})=>Object.freeze({
      key:'Only for games without DLSS/'+name,dest:name,size,sha256
    })));
  }
  return rule;
}
const rules=Object.fromEntries(Object.entries(contracts).map(([id,v])=>[id,Array.isArray(v)?v.map(contract):contract(v)]));
function reviewBaseline(provider, version) {
  if (!Object.hasOwn(rules,provider)) return null;
  const entry=rules[provider];
  const rule=Array.isArray(entry) ? entry.find(r=>version?.startsWith(r.branch+'.')) : entry;
  if (!rule) return null;
  const {branch,patch,host,shape,abi,markers,companions}=rule;
  return {branch,patch,host,shape,abi,markers:[...markers],companions:companions || []};
}
function publishedBuild(c) {
  const entry = Object.hasOwn(rules,c.provider) && rules[c.provider];
  if (!entry || c.prerelease || c.stale || c.withdrawn || !digestPattern.test(c.sha256) ||
      !Number.isSafeInteger(c.size) || c.size<=0 || c.size>512*1024*1024) return null;
  const repo = PROVIDERS[c.provider].repo;
  if (c.repo && c.repo!==repo) return null;
  const list = Array.isArray(entry) ? entry : [entry];
  let rule, match;
  for (const item of list) {
    if (c.component!==item.component) continue;
    const hit = item.name.exec(c.name);
    if (hit && hit[1].startsWith(item.branch+'.')) { rule=item; match=hit; break; }
  }
  if (!rule) return null;
  const version=match[1], patch=version.split('.').pop();
  if (!/^(?:0|[1-9]\d{0,5})$/.test(patch)) return null;
  const delta=c.provider==='sm86-delta', grouped=!!PROVIDERS[c.provider].releaseTag;
  const revision=delta ? '+rtxfg.'+match[2]+(match[3]?'.hf'+match[3]:'') : '';
  if (+patch<rule.patch || (delta && (!/^[1-9]\d{0,3}$/.test(match[2]) || (match[3] && !/^[1-9]\d{0,3}$/.test(match[3]))))) return null;
  const tag=grouped?'payloads':c.provider==='sm86'?version:'v'+version;
  if (c.tag!==tag || c.url!=='https://github.com/'+repo+'/releases/download/'+tag+'/'+c.name ||
      (grouped && match.at(-1)!==c.sha256.slice(0,12)) || (c.version && c.version!==version+revision)) return null;
  const prefix=c.provider==='sm86-complete' ? 'dlssg-'+version : delta ? c.name.split('-complete-')[0] : '';
  const newer=+patch>rule.patch || (delta && (+match[2]>1 || (+match[2]===1 && +match[3]>0)));
  return {rule,version:version+revision,baseVersion:version,prefix,newer};
}
function offer(c) {
  const runtime = require('./runtime-release-policy').offer(c);
  if (runtime) return runtime;
  const build=publishedBuild(c);
  return build?.newer ? build : null;
}
function bundledMember(name,prefix) {
  if (!prefix) return name;
  if (!name.startsWith(prefix+'-')) return null;
  const match=/^([a-z0-9_-]+)-[a-f0-9]{12}\/(.+)$/.exec(name.slice(prefix.length+1));
  return match && match[1]+'/'+match[2];
}
function expectedFiles(rule) {
  if (rule.template) {
    const pack=packs.find(p=>p.id===rule.template);
    const prefix=rule.template==='sm86-043'?'dlssg-0.4.3':rule.template==='sm86-delta-043'?'rtxfg-0.4.3-dx12-vulkan-r1':'';
    return pack.files.map(f=>({...f,key:bundledMember(f.archivePath,prefix),dest:f.path.slice(('enhanced/'+pack.id+'/').length)}));
  }
  if (rule.component==='optiscaler') return opti.files.map(f=>({...f,key:f.path,dest:f.path}));
  return [{key:rule.host,dest:rule.host},...(rule.companions || [])];
}
async function publisherMatches(file,signal,publicKey='AlBkq8AM888tdZBoPjeJrhyqB7ndqa/zI+wE8lBW7B4=') {
  if (process.platform!=='win32') return false;
  const shell=path.join(process.env.SystemRoot,'System32/WindowsPowerShell/v1.0/powershell.exe');
  const script="$s=Get-AuthenticodeSignature -LiteralPath $env:NF_PATCH_SIGNED_FILE; if ($s.Status -ne 'Valid') {exit 1}; " +
    "$key=[Convert]::ToBase64String([Security.Cryptography.SHA256]::Create().ComputeHash($s.SignerCertificate.GetPublicKey())); " +
    "if ($key -ceq $env:NF_PATCH_SIGNER_KEY) {exit 0}; exit 1";
  try {
    // A parent PowerShell 7 session can export an incompatible security module.
    await promisify(execFile)(shell,['-NoProfile','-NonInteractive','-Command',script],{
      env:{...process.env,PSModulePath:path.join(path.dirname(shell),'Modules'),NF_PATCH_SIGNED_FILE:file,NF_PATCH_SIGNER_KEY:publicKey},windowsHide:true,timeout:20000,signal});
    return true;
  } catch { signal?.throwIfAborted(); return false; }
}
async function assess(c,root,{signal}={}) {
  const runtimes=require('./runtime-release-policy');
  const runtime=runtimes.offer(c);
  if (runtime) return runtimes.assess(runtime,root,signal,publisherMatches);
  const plan=publishedBuild(c);
  if (!plan) return null;
  const {rule,prefix}=plan, files=new Map();
  const {filesIn}=require('./component-archive'), {digest}=require('./component-library');
  for (const file of filesIn(root)) {
    const rel=path.relative(root,file).split(path.sep).join('/');
    const key=bundledMember(rel,prefix);
    if (!key || files.has(key)) return {issue:'layout'};
    files.set(key,{rel,file});
  }
  const layout=[...files.keys()].filter(p=>!(/\.(md|png|svg|html)$/i.test(p)&&!/license|notice/i.test(p))).sort();
  if (hash(JSON.stringify(layout))!==rule.shape) return {issue:'layout'};
  const host=files.get(rule.host).file;
  if (pe.interfaceDigest(host)!==rule.abi || pe.findMarkers(host,rule.markers).size!==rule.markers.length ||
      (!rule.template && pe.getFileVersion(host)?.split('.').slice(0,3).join('.')!==plan.baseVersion)) return {issue:'binary'};
  let declared;
  if (c.provider==='sm86') {
    const manifest=files.get('manifest.json').file;
    if (fs.statSync(manifest).size>1024*1024) return {issue:'files'};
    let data;
    try { data=JSON.parse(await fs.promises.readFile(manifest,'utf8')); } catch { return {issue:'files'}; }
    const bundle=data?.bundle;
    if (data?.project!=='dlssg' || data.configuration!=='Release' || bundle?.version!==plan.baseVersion ||
        bundle.runtime_packaged!==true || bundle.runtime_path!=='dlssg_sm86/runtime/nvngx_dlssg.dll' ||
        bundle.backend_path!=='dlssg_sm86/backend/sm86_backend.dll' || bundle.kernel_pack_path!=='dlssg_sm86/kernels/fg_kernels.dll' ||
        data.build_checks?.passed!==true || !Array.isArray(data.files)) return {issue:'files'};
    declared=new Map(data.files.map(f=>[f?.path,f]));
    if (declared.size!==data.files.length || declared.get(bundle.runtime_path)?.sha256!==bundle.runtime_sha256 ||
        declared.get('dlssg_sm86/sr/nvngx_dlss.dll')?.sha256!==bundle.sr_runtime_sha256) return {issue:'files'};
  }
  if (PROVIDERS[c.provider].releaseTag && !await publisherMatches(host,signal)) return {issue:'signer'};
  const members=[];
  for (const f of expectedFiles(rule)) {
    signal?.throwIfAborted();
    if (!files.has(f.key)) return {issue:'layout'};
    const {file,rel}=files.get(f.key);
    const sha256=await digest(file),size=(await fs.promises.stat(file)).size;
    if (declared && (declared.get(rel)?.sha256!==sha256 || declared.get(rel)?.size!==size)) return {issue:'files'};
    if (((f.sha256 && f.sha256!==sha256) || (f.size && f.size!==size)) && f.key!==rule.host &&
        !(rule.template && f.dest==='dlssg_sm86/backend/sm86_backend.dll' && pe.interfaceDigest(file)==='50004b6f677d5896f48a5776b8e71469252b196ef32dd96ecc7f07f1c80a369e')) return {issue:'files'};
    members.push({rel,sha256,size});
  }
  if (c.provider==='encore' && await digest(files.get('THIRD-PARTY-NOTICES.md').file)!==require('./engine-packages').byVersion('encore','2.5.2').notice.sha256) return {issue:'files'};
  if (c.provider==='optiscaler-presr' && !require('./optiscaler-streamline').resolveFiles(companion)) return {issue:'companion'};
  return {members};
}
module.exports={offer,assess,expectedFiles,bundledMember,reasons,reviewBaseline};
