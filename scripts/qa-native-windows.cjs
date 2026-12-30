'use strict';
// Inspect NSIS payloads without installing or uninstalling anything on the host.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const {spawnSync} = require('node:child_process');
const {createHash} = require('node:crypto');
const {version,distribution} = require('../package.json');
const {bootstrapper,pins} = require('./native-webview2.cjs');
const {setup,portable:portableName} = require('./native-checksums.cjs').names(version);
const name = distribution.channel==='preview' ? 'NeuralFrame Native Preview.exe' : 'NeuralFrame Native.exe';

function inventory(folder,reference=false) {
  const files = {};
  for (const entry of fs.readdirSync(folder,{recursive:true,withFileTypes:true})) {
    if (entry.isDirectory()) continue;
    assert.ok(entry.isFile(),'Unexpected link in desktop resources');
    const file=path.join(entry.parentPath,entry.name);
    const rel=path.relative(folder,file);
    if (reference && rel.startsWith(path.join('runtime','WebView2')+path.sep)) continue;
    if (reference && rel===path.join('runtime','.webview2-acl-v1')) continue;
    let bytes=fs.readFileSync(file);
    if (reference && rel===path.join('runtime','build.json')) {
      const manifest=JSON.parse(bytes);
      assert.equal(manifest.updates,'manual');
      assert.equal(manifest.webview2,'fixed');
      delete manifest.browserVersion;
      manifest.webview2='evergreen';
      if (distribution.channel==='independent' && /^\d+\.\d+\.\d+$/.test(version)) manifest.updates='windows-native';
      bytes=Buffer.from(JSON.stringify(manifest,null,2));
    }
    assert.ok(!Object.hasOwn(files,rel===name?'NeuralFrame.exe':rel));
    files[rel===name ? 'NeuralFrame.exe' : rel]=createHash('sha256').update(bytes).digest('hex');
  }
  if (reference) files[path.join('runtime',bootstrapper)]=pins.bootstrapper.sha256;
  return files;
}

function verifyRunningPortable(tmp,reference) {
  const executables=fs.readdirSync(tmp,{recursive:true}).filter(rel=>path.basename(rel)===name);
  assert.equal(executables.length,1,'Only one portable desktop should be unpacked');
  assert.deepEqual(inventory(path.dirname(path.join(tmp,executables[0]))),inventory(reference,true));
}

async function verifyInstallers(tmp,app,env) {
  const files=[setup,portableName].map(basename=>{
    const file=path.join(__dirname,'..','dist',basename);
    const digest=createHash('sha256').update(fs.readFileSync(file)).digest('hex');
    assert.equal(fs.readFileSync(file+'.sha256','utf8').trim(),digest+'  '+basename);
    require('./native-checksums.cjs').verify(path.dirname(file),basename,digest);
    return file;
  });
  if(distribution.channel==='independent' && !version.includes('-')){
    // Run the production Rust resolver with mocked rate-limited HTTP and the
    // actual files. No network, user download directory or installer launch.
    const result=spawnSync('cargo',['test','--manifest-path','src-tauri/Cargo.toml','--locked',
      '-p','neuralframe-engine','software::tests::native_release_manifest_resolves_both_windows_editions',
      '--','--exact'],{cwd:path.join(__dirname,'..'),windowsHide:true,encoding:'utf8',
      env:{...process.env,NEURALFRAME_TEST_INSTALLERS_DIR:path.dirname(files[0])}});
    if(result.error)throw result.error;
    assert.equal(result.status,0,result.stdout+result.stderr);
    assert.match(result.stdout,/1 passed; 0 failed/);
    console.log('Rust updater verified both native installers with the offline release manifest.');
  }
  const output=path.join(tmp,'setup-payload');
  const {getPath7za}=require('app-builder-lib/out/toolsets/7zip');
  const result=spawnSync(await getPath7za(),['x','-y','-o'+output,files[0]],
    {windowsHide:true,encoding:'utf8'});
  if(result.error) throw result.error;
  assert.equal(result.status,0,result.stderr||result.stdout);
  assert.deepEqual(inventory(output),inventory(app,true),'Setup payload must match the verified ZIP');
  console.log('Setup contains the pinned bootstrapper and matches the shared desktop files.');
  const portable=path.join(tmp,path.basename(files[1]));
  fs.copyFileSync(files[1],portable);
  const check=spawnSync(process.execPath,[path.join(__dirname,'qa-native.cjs'),portable,'--backend-only'],{
    cwd:tmp,stdio:'inherit',windowsHide:true,env:{...env,NEURALFRAME_QA_FIXED:'',NEURALFRAME_QA_PORTABLE_REFERENCE:app}
  });
  if(check.error) throw check.error;
  assert.equal(check.status,0,'Portable desktop must pass native backend checks');
  console.log('Portable payload matches the ZIP and starts without a developer PATH.');
}

module.exports={verifyInstallers,verifyRunningPortable};
