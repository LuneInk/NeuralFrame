'use strict';
// Component identities are independent of app versions and file version resources.
// Native panel adapters remain pinned until their ABI has been checked.
const DEFINITIONS = Object.freeze(require('./component-definitions.json'));
const {PROVIDERS}=require('./component-sources');
function requiredPackageFiles(component, names) {
  // Universal releases through v1.4.x used this DLL name. Preserve it in the
  // library so the pinned adapter still identifies only its supported binaries.
  if (component === 'mfg-universal') {
    const available = new Set(names.map(name => name.toLowerCase()));
    if (available.has('rtxmfg.dll') && !available.has('mfgunlocker.dll')) return ['RTXMFG.dll'];
  }
  return DEFINITIONS[component].files;
}
// The release ZIP and the model DLL inside it have distinct fingerprints.
function rankFtwModel(version) {
  const sha256 = require('./component-model-archives.json')[version];
  const repo = PROVIDERS['rhi-nr'].repo;
  const tag = 'dlssnr-' + version;
  const name = 'nvngx_dlssnr_' + version + '.zip';
  const id = 'rankftw-nr-' + version;
  const model = require('./neural-catalog.json').models.find(item => item.downloadId === id);
  return Object.freeze({
    id, provider:'rhi-nr', component:'dlss-nr', repo, tag, name, downloadable:true,
    url:`https://github.com/${repo}/releases/download/${tag}/${name}`,
    releaseUrl:`https://github.com/${repo}/releases/tag/${tag}`,
    size:model.downloadSize, sha256, modelSha256:model.sha256
  });
}
const RANKFTW_NR_SFV2 = rankFtwModel('310.8.SF-v2');
const RANKFTW_NR_310916 = rankFtwModel('310.9.16');
const engineVersionCache = new Map();
function builtins(payload, overlayDir, bundledRoot = payload) {
  const path=require('path'),fs=require('fs'),result=[];
  const add=(component,version,files)=>{if(Object.values(files).every(f=>fs.existsSync(f)))result.push({component,version,files,source:'已适配组件缓存',trustedAdapter:true});};
  const engineVersion = (component,file) => {
    if (!fs.existsSync(file)) return 'local';
    const stat=fs.statSync(file), stamp=`${stat.size}:${stat.mtimeMs}:${stat.ctimeMs}`;
    const old=engineVersionCache.get(file);
    if(old?.stamp===stamp)return old.version;
    const sha256 = require('crypto').createHash('sha256').update(fs.readFileSync(file)).digest('hex');
    const version=require('./engine-packages').identify(component,sha256).version || 'local';
    if(engineVersionCache.size>32)engineVersionCache.clear();
    engineVersionCache.set(file,{stamp,version});
    return version;
  };
  const encoreFile=path.join(payload,'enhanced/encore/rtx-encore.dll');
  const encoreFiles={'rtx-encore.dll':encoreFile}, encoreNotice=path.join(payload,'enhanced/encore/THIRD-PARTY-NOTICES.md');
  if(fs.existsSync(encoreNotice))encoreFiles['THIRD-PARTY-NOTICES.md']=encoreNotice;
  add('encore',engineVersion('encore',encoreFile),encoreFiles);
  for(const [folder,label] of [['streamline','310.9.1'],['enhanced/streamline-2.14.16','310.9.16']])for(const [id,name] of [['dlss-sr','nvngx_dlss.dll'],['dlss-fg','nvngx_dlssg.dll']])add(id,label,{[name]:path.join(payload,folder,name)});
  for (const pack of require('./runtime-catalog.json').packs.filter(p=>p.id==='rr-baseline' || p.id==='rr-modern' || p.id==='xemfg-intel')) {
    const names=DEFINITIONS[pack.component].files;
    const members=pack.files.filter(f=>names.includes(path.basename(f.path)));
    add(pack.component,pack.version,Object.fromEntries(members.map(f=>[path.basename(f.path),path.join(payload,f.path)])));
  }
  add('dlss-nr','310.8.SF-v2',{'nvngx_dlssnr.dll':path.join(payload,'streamline/nvngx_dlssnr.dll')});
  add('renodx-nr','8.5.0-rc10',{'renodx-dlss5.addon64':path.join(payload,'renodx-dlss5.addon64')});
  add('renodx-multipass','SF 26.1003.2350',{'renodx-dlss.addon64':path.join(payload,'feeder/host64/renodx-dlss.addon64')});
  add('mfg-renodx','1.5.5',{'renodx-mfgunlock.addon64':path.join(payload,'enhanced/mfg/renodx-mfgunlock.addon64')});
  const mfgFile=path.join(payload,'enhanced/mfg/MFGUnlocker.dll');
  add('mfg-universal',engineVersion('mfg-universal',mfgFile),{'MFGUnlocker.dll':mfgFile});
  const mfgOptiscalerFile=path.join(payload,'enhanced/mfg-optiscaler-170/MFGUnlocker.dll');
  add('mfg-universal',engineVersion('mfg-universal',mfgOptiscalerFile),{'MFGUnlocker.dll':mfgOptiscalerFile});
  for(const [folder,version] of [['feeder','1.17.0'],['enhanced/feeder-1.19.0','1.19.0']]) {
    const root=path.join(payload,folder);add('feeder',version,{
      'dlss5-feed.addon32':path.join(root,'dlss5-feed.addon32'),'dlss5-feed.addon64':path.join(root,'dlss5-feed.addon64'),
      'dlss5-feed-host64.exe':path.join(root,version==='1.19.0'?'host64/dlss5-feed-host64.exe':'dlss5-feed-host64.exe'),
      'DLSS5_Feed.fx':path.join(root,'reshade-shaders/Shaders/DLSS5_Feed.fx')});
  }
  add('reshade','6.8.0',Object.fromEntries(DEFINITIONS.reshade.files.map(n=>[n,path.join(payload,'reshade-vulkan',n)])));
  const localizationDir = path.join(bundledRoot,'enhanced/zh-cn');
  const preloaderPath = path.join(localizationDir,'winmm.dll');
  if (fs.existsSync(preloaderPath)) {
    const digest = require('crypto').createHash('sha256').update(fs.readFileSync(preloaderPath)).digest('hex');
    const current = require('./runtime-catalog.json').packs.find(p=>p.id==='localization').files.find(f=>f.path.endsWith('/winmm.dll'));
    const version = digest === current.sha256 ? '2.3.1-nf.1' : digest === 'd46783325e8c834bad740e1dc4b0296caabb9d193a9203905b2f52308c5660fa' ? 'bb72b7c' : 'local';
    add('preloader',version,{'winmm.dll':preloaderPath});
  }
  const localization = require('./runtime-catalog.json').packs.find(p=>p.id==='localization');
  const localizedFiles = Object.fromEntries(DEFINITIONS.localization.files.map(n=>[n,path.join(localizationDir,n)]));
  if (Object.values(localizedFiles).every(f=>fs.existsSync(f))) {
    const current = Object.entries(localizedFiles).every(([name,file])=>{
      const sha = require('crypto').createHash('sha256').update(fs.readFileSync(file)).digest('hex');
      return localization.files.some(entry=>path.basename(entry.path)===name && entry.sha256===sha);
    });
    add('localization',current ? localization.version : 'local',localizedFiles);
  }
  if(overlayDir)add('overlay','zh1.10',{'dlss5-lab-overlay.addon64':path.join(overlayDir,'dlss5-lab-overlay.addon64')});
  return result;
}
module.exports={DEFINITIONS,PROVIDERS,RANKFTW_NR_SFV2,RANKFTW_NR_310916,builtins,requiredPackageFiles};
