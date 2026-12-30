'use strict';
const fs = require('node:fs');
const path = require('node:path');
const {spawnSync} = require('node:child_process');
const root = path.resolve(__dirname, '..');
const command = process.argv[2];
const args = process.argv.slice(3);
const release = command === 'build';
const hot = command === 'dev' || command === 'dev-smoke';
const mode = release ? 'release' : 'debug';
const target = path.resolve(root,process.env.CARGO_TARGET_DIR || 'src-tauri/target',mode);
const cargo = ['--manifest-path','src-tauri/Cargo.toml','--workspace','--locked'];
const env = {...process.env};
delete env.TAURI_CONFIG;
delete env.NEURALFRAME_DEV_UI;
if (hot) env.TAURI_CONFIG=JSON.stringify({build:{devUrl:'http://127.0.0.1:5173/'}});
function run(program, args, vars=env) {
  const child=spawnSync(program,args,{cwd:root,env:vars,stdio:'inherit',windowsHide:true});
  if (child.error) throw child.error;
  if (child.status!==0) process.exit(child.status||1);
}
const node = (...args) => run(process.execPath,args);
function prepareResources(dest) {
  for (const [source, name] of [['runtime-bootstrap','payload'],['overlay-native','overlay']]) {
    const from=path.join(root,'dist',source);
    if (fs.existsSync(from)) fs.cpSync(from,path.join(dest,name),{
      recursive:true,filter:file=>!/(?:\.obj|\.lib)$/i.test(file)
    });
    else console.warn('No '+source+' found. Native add-ons are unavailable for this build.');
  }
}
function nativeBuild() {
  if (!process.env.npm_execpath) throw Error('Use the native npm scripts.');
  if (release) {
    node('scripts/verify-runtime-bootstrap.js');
  }
  const panel='dist/overlay-native/dlss5-lab-overlay.addon64';
  if (release && !fs.existsSync(panel)) node(process.env.npm_execpath,'run','overlay:build:native');
  if (release || fs.existsSync(panel)) node('scripts/test-overlay-profile.js',panel,'--native');
  if (!hot) run(process.execPath,[process.env.npm_execpath,'run','build:ui'],{...env,NEURALFRAME_NATIVE_UI:'1'});
  // Only test and prepare need the Node binding used for differential tests.
  const parity = command === 'test' || command === 'prepare';
  const build = parity ? cargo : ['--manifest-path','src-tauri/Cargo.toml','-p','neuralframe','--locked'];
  run('cargo',['build',...build,'--features',hot?'dev-server':'custom-protocol',...(release?['--release']:[])]);
  if (parity) {
    const library=path.join(target, 'neuralframe_bindings.dll');
    const local=path.join(root,'src-tauri','neuralframe.node');
    if (!fs.existsSync(local) || !fs.readFileSync(library).equals(fs.readFileSync(local))) {
      fs.copyFileSync(library,local);
    }
  }
  if (!release) prepareResources(path.join(root,'dist','native-dev'));
}
if (process.platform!=='win32' || process.arch!=='x64') {
  // Preserve the existing Linux/Proton desktop. Native commands fail clearly
  // on unsupported targets, and Windows never silently switches backends.
  if (['start','dev'].includes(command) && process.env.npm_lifecycle_event===command) {
    node(process.env.npm_execpath,'run',command+':electron','--',...args);
    process.exit(0);
  }
  throw Error('Native desktop target: Windows x64');
}
if (command==='runtime' && (!process.env.NEURALFRAME_TEST_REFERENCE_DIR || !process.env.NEURALFRAME_TEST_PAYLOAD_DIR))
  throw Error('Set NEURALFRAME_TEST_PAYLOAD_DIR and NEURALFRAME_TEST_REFERENCE_DIR for the real-archive checks.');
if (!['start','build','dev','dev-smoke','test','smoke','prepare','runtime'].includes(command)) throw Error('Unknown desktop action.');
nativeBuild();
if (release) {
  node('scripts/package-native.cjs',target);
  if (args.includes('--windows') || args.includes('--portable'))
    node('scripts/package-native-windows.cjs',...args);
} else if (hot) {
  node('scripts/native-dev.mjs',path.join(target,'neuralframe.exe'),...(command==='dev-smoke'?['--qa']:[]),...args);
} else if (command === 'start') {
  run(path.join(target,'neuralframe.exe'),args);
} else if (command === 'runtime') {
  run('cargo',['test',...cargo,'--features','custom-protocol','--','--include-ignored','--test-threads=2']);
  node('scripts/qa-native.cjs',path.join(target,'neuralframe.exe'),'--install-only');
} else if (command === 'test') {
  run('cargo',['test',...cargo,'--features','custom-protocol']);
  run(process.execPath,[process.env.npm_execpath,'run','test:ci'],{...env,NEURALFRAME_USE_RUST:'1'});
  const files=fs.readdirSync(path.join(root,'test/native')).filter(name=>name.endsWith('.cjs')).sort();
  run(process.execPath,['--test','--test-concurrency=2',...files.map(name=>'test/native/'+name)],
    {...env,NEURALFRAME_USE_RUST:'0'});
} else if(command==='smoke'){
  node('scripts/qa-native.cjs',path.join(target,'neuralframe.exe'));
}
