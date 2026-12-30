'use strict';
// Build from an explicit set of inputs. Never copy a checkout, developer
// profile, development dependencies, or an earlier release into the archive.
const fs = require('node:fs');
const path = require('node:path');
const {createHash, randomUUID} = require('node:crypto');
const {execFileSync} = require('node:child_process');
const {pipeline} = require('node:stream/promises');
const {ZipFile} = require('yazl');
const root = path.resolve(__dirname, '..');
const dist = path.join(root, 'dist');
const pkg = require('../package.json');
const target = path.resolve(process.argv[2] || path.join(root, 'src-tauri/target/release'));
const {expandFixed,pins} = require('./native-webview2.cjs');
const stem = path.basename(require('./native-checksums.cjs').names(pkg.version).standalone,'.zip');
const output = path.join(dist, stem + '.zip');
const entries = new Map();

function add(name, file) {
  if (name.includes('\\') || name.split('/').some(x => !x || x === '.' || x === '..') ||
      entries.has(name) || !fs.lstatSync(file).isFile()) throw Error('Invalid input ' + name);
  entries.set(name, file);
}
function rustNotices() {
  const metadata = JSON.parse(execFileSync('cargo', ['metadata', '--format-version', '1', '--locked',
    '--features', 'custom-protocol', '--filter-platform', 'x86_64-pc-windows-msvc',
    '--manifest-path', 'src-tauri/Cargo.toml'],
    {cwd:root, encoding:'utf8', maxBuffer:64*1024*1024, windowsHide:true}));
  // Cargo metadata describes every workspace member. Keep the application's
  // dependency graph, including build dependencies, but leave out crates
  // used exclusively by the differential Node-API test harness.
  const graph = new Map(metadata.resolve.nodes.map(n=>[n.id,n.deps]));
  const desktop = metadata.packages.find(p=>!p.source && p.name==='neuralframe');
  if (!desktop || !graph.has(desktop.id)) throw Error('Missing Windows desktop dependency graph');
  const included = new Set([desktop.id]);
  for (const id of included) {
    for (const dep of graph.get(id)) {
      if (dep.dep_kinds.some(k=>k.kind!=='dev')) included.add(dep.pkg);
    }
  }
  const notices = ['NeuralFrame native build — Rust dependency notices'];
  const licenses = new Map();
  for (const p of metadata.packages.filter(p=>p.source && included.has(p.id))) {
    const dir = path.dirname(p.manifest_path);
    const title = p.name + ' ' + p.version;
    notices.push([title,p.license,p.repository || 'https://crates.io/crates/' + p.name].filter(Boolean).join(' | '));
    for (const entry of fs.readdirSync(dir, {withFileTypes:true})) {
      if (!entry.isFile() || !/^(licen[cs]e|copying|notice)(\.|$|-)/i.test(entry.name)) continue;
      const body = fs.readFileSync(path.join(dir, entry.name),'utf8').trim();
      if (!licenses.has(body)) licenses.set(body, []);
      licenses.get(body).push(title);
    }
  }
  for (const [body, packages] of licenses) notices.push('', packages.join(', '), '', body);
  return notices.join('\n') + '\n';
}
function uiNotices() {
  const packages = ['react','react-dom','scheduler','lucide-react'];
  return packages.map(name=>{
    const dir = path.join(root,'node_modules',name);
    const {version} = JSON.parse(fs.readFileSync(path.join(dir,'package.json'),'utf8'));
    return name+' '+version+'\n\n'+fs.readFileSync(path.join(dir,'LICENSE'),'utf8').trim()+'\n';
  }).join('\n');
}
async function build() {
  if (process.platform !== 'win32' || process.arch !== 'x64' || +process.versions.node.split('.')[0] < 24)
    throw Error('Use x64 Node.js 24 or newer on Windows');
  const config = require('../src-tauri/tauri.conf.json');
  if (config.version !== pkg.version || !/^\d+\.\d+\.\d+([-+][\w.-]+)?$/.test(pkg.version))
    throw Error('Check the application version in package.json and tauri.conf.json');
  require('./verify-release-inputs.cjs').verifyNative(root,pkg,{nativeDesktop:true,rebuild:true});
  fs.mkdirSync(dist, {recursive:true});
  add('NeuralFrame.exe', path.join(target, 'neuralframe.exe'));
  for (const file of ['LICENSE','THIRD_PARTY_NOTICES.md']) add(file, path.join(root, file));
  for (const file of require('./native-resources.cjs').files) {
    add('runtime/payload/' + file.path, path.join(dist,'runtime-bootstrap',file.path));
  }
  for (const name of ['dlss5-lab-overlay.addon64','LICENSE','LICENSE-ImGui.txt','LICENSE-ReShade.md','README.md']) {
    add('runtime/overlay/' + name,path.join(dist,'overlay-native',name));
  }

  const buffers = new Map([
    ['runtime/Rust-NOTICES.txt',Buffer.from(rustNotices())],
    ['runtime/UI-NOTICES.txt',Buffer.from(uiNotices())]
  ]);
  const metadata = {version:pkg.version,backend:'rust',target:'windows-x64',desktop:'tauri',updates:'manual'};
  if (process.argv.includes('--windows') || process.argv.includes('--portable')) {
    await require('./package-native-windows.cjs').packageWindows(entries,buffers,{...metadata,webview2:'evergreen'});
    if (process.argv.includes('--portable')) return;
  }
  const staging = output + '.' + randomUUID() + '.tmp';
  const temp = fs.mkdtempSync(path.join(dist,'native-fixed-'));
  try {
    const {folder,files} = await expandFixed(temp);
    for (const file of files) add('runtime/WebView2/'+file,path.join(folder,file));
    buffers.set('runtime/build.json',Buffer.from(JSON.stringify({
      ...metadata,webview2:'fixed',browserVersion:pins.fixed.version
    },null,2)));
    const zip = new ZipFile();
    const prefix = stem + '/';
    const options = {mtime:new Date(2000,0,1), forceDosTimestamp:true};
    for (const [name,file] of [...entries].sort(([a],[b])=>a.localeCompare(b,'en')))
      zip.addFile(file,prefix+name,options);
    for (const [name,bytes] of buffers) zip.addBuffer(bytes,prefix+name,options);
    const written = pipeline(zip.outputStream,fs.createWriteStream(staging,{flags:'wx'}));
    zip.on('error', err=>zip.outputStream.destroy(err));
    zip.end();
    await written;
    const sha = createHash('sha256');
    for await (const chunk of fs.createReadStream(staging)) sha.update(chunk);
    fs.renameSync(staging, output);
    const checksum = sha.digest('hex') + '  ' + path.basename(output);
    fs.writeFileSync(output + '.sha256', checksum + '\n');
    require('./native-checksums.cjs').update(dist,pkg.version,[checksum]);
    console.log(output, fs.statSync(output).size, 'bytes');
    console.log(checksum);
  } finally {
    fs.rmSync(staging, {force:true});
    if (path.dirname(temp)===dist && path.basename(temp).startsWith('native-fixed-'))
      fs.rmSync(temp,{recursive:true,force:true,maxRetries:6,retryDelay:200});
  }
}
build().catch(error=>{console.error(error);process.exitCode=1;});
