'use strict';
const assert = require('node:assert/strict');
const {spawnSync} = require('node:child_process');
const {createHash} = require('node:crypto');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const {unpack} = require('../src/core/component-archive');
const {version,distribution} = require('../package.json');
const {pins,verifyFixed}=require('./native-webview2.cjs');
const stem = path.basename(require('./native-checksums.cjs').names(version).standalone,'.zip');
const zip = path.resolve(__dirname,'../dist',stem + '.zip');

function verifyResourceTree(root, expected) {
  const actual = fs.readdirSync(root,{recursive:true,withFileTypes:true})
    .filter(entry=>!entry.isDirectory()).map(entry=>{
      assert.ok(entry.isFile(),'Unexpected link in packaged resources: '+entry.name);
      return path.relative(root,path.join(entry.parentPath,entry.name)).split(path.sep).join('/');
    });
  assert.deepEqual(actual.sort(),Object.keys(expected).sort(),'Packaged resource inventory');
  for (const [name,{size,sha256}] of Object.entries(expected)) {
    const bytes=fs.readFileSync(path.join(root,name));
    assert.equal(bytes.length,size,name);
    assert.equal(createHash('sha256').update(bytes).digest('hex'),sha256,name);
  }
}

async function check() {
  const hash = createHash('sha256');
  for await (const block of fs.createReadStream(zip)) hash.update(block);
  const checksum = hash.digest('hex');
  assert.equal(fs.readFileSync(zip + '.sha256','utf8').trim(),checksum + '  ' + path.basename(zip));
  require('./native-checksums.cjs').verify(path.dirname(zip),path.basename(zip),checksum);
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(),'nf-portable-'));
  try {
    const base = path.join(tmp, '发布包 验证');
    fs.mkdirSync(base);
    await unpack(zip,base);
    assert.deepEqual(fs.readdirSync(base),[stem]);
    const app = path.join(base,stem);
    const runtime = path.join(app,'runtime');
    const manifest = JSON.parse(fs.readFileSync(path.join(runtime, 'build.json'),'utf8'));
    assert.equal(manifest.version, version);
    assert.equal(manifest.desktop,'tauri');
    assert.equal(manifest.updates,'manual');
    assert.equal(manifest.webview2,'fixed');
    assert.equal(manifest.browserVersion,pins.fixed.version);
    const browser = path.join(runtime,'WebView2');
    const official = await verifyFixed(browser);
    console.log('Verified WebView2',manifest.browserVersion,official.length,'files');
    assert.equal(manifest.target,'windows-x64');
    const {overlay}=require('../build/native-inputs.json');
    verifyResourceTree(path.join(runtime,'overlay'), {
      [overlay.binary]:overlay.profiles[distribution.userDataDirectory+'-Native'], ...overlay.notices
    });
    const {files}=require('./native-resources.cjs');
    verifyResourceTree(path.join(runtime,'payload'),Object.fromEntries(files.map(file=>[file.path,file])));
    assert.equal(manifest.backend,'rust');
    assert.ok(!Object.hasOwn(manifest,'node'));
    assert.deepEqual(fs.readdirSync(app).sort(),['LICENSE','NeuralFrame.exe','THIRD_PARTY_NOTICES.md','runtime'].sort());
    assert.deepEqual(fs.readdirSync(runtime).sort(),['overlay','payload','WebView2','build.json','Rust-NOTICES.txt','UI-NOTICES.txt'].sort());
    const notices=fs.readFileSync(path.join(runtime,'UI-NOTICES.txt'),'utf8');
    for (const name of ['react','react-dom','scheduler','lucide-react']) assert.match(notices,new RegExp('^'+name+' [0-9]','m'));
    const licenses=fs.readFileSync(path.join(runtime,'Rust-NOTICES.txt'),'utf8');
    assert.match(licenses,/^tauri 2\./m);
    assert.match(licenses,/^reqwest 0\./m);
    assert.doesNotMatch(licenses,/^napi(?:-\S+)? \d/m);
    for(const entry of fs.readdirSync(app,{recursive:true})) {
      if(entry.startsWith(path.join('runtime','WebView2')+path.sep))continue; // full tree verified above
      assert.doesNotMatch(entry,/(^|[\\/])(?:node(?:\.exe|_modules)?|electron(?:\.exe)?|host)([\\/]|$)|\.(?:node|[mc]?js|asar)$/i);
    }
    const addon=path.join(runtime,'overlay','dlss5-lab-overlay.addon64');
    const panelCheck=spawnSync(process.execPath,[path.join(__dirname,'test-overlay-profile.js'),addon,'--native'],
      {stdio:'inherit',windowsHide:true});
    assert.equal(panelCheck.status,0,'ZIP contains the matching panel build');
    // Only the external QA driver uses Node. The relocated desktop must boot
    // with neither developer tools nor a private JS runtime on its PATH.
    const env = {...process.env, NEURALFRAME_PORTABLE_QA:'1',NEURALFRAME_DISABLE_APP_UPDATES:'1',
      NEURALFRAME_QA_FIXED:browser};
    for (const key of Object.keys(env)) if (/^(path|node_path|node_options|neuralframe_dev_node)$/i.test(key)) delete env[key];
    env.Path = ['System32','System32\\WindowsPowerShell\\v1.0',''].map(dir=>path.join(process.env.SystemRoot,dir)).join(';');
    console.log('Relocated Rust desktop verified',checksum);
    const args = [path.join(__dirname,'qa-native.cjs'),path.join(app,'NeuralFrame.exe')];
    if (process.argv.includes('--directx-only')) args.push('--directx-only');
    const result = spawnSync(process.execPath,args,
      {cwd:tmp,env,stdio:'inherit',windowsHide:true});
    if (result.error) throw result.error;
    assert.equal(result.status,0);
    if (process.argv.includes('--windows')) await require('./qa-native-windows.cjs').verifyInstallers(tmp,app,env);
  } finally {
    if (path.dirname(tmp)===path.resolve(os.tmpdir()) && path.basename(tmp).startsWith('nf-portable-'))
      fs.rmSync(tmp,{recursive:true,force:true,maxRetries:12,retryDelay:200});
  }
}
check().catch(err=>{console.error(err);process.exitCode=1;});
