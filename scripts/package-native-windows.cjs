'use strict';

// Reuse the project's NSIS installer templates without invoking the Electron
// packager. The two lightweight editions share the verified desktop inputs
// and Microsoft's bootstrapper. Never include the standalone browser here.
// Keep the app id, installation folder, shortcuts and upgrade files separate
// from existing installations of the Electron edition.
const fs = require('node:fs');
const path = require('node:path');
const {createHash} = require('node:crypto');
const {build, Platform, Arch} = require('electron-builder');
const {acquire,bootstrapper,pins} = require('./native-webview2.cjs');
const pkg = require('../package.json');
const root = path.resolve(__dirname,'..');
const dist = path.join(root,'dist');
const productName = pkg.distribution.channel==='preview' ? 'NeuralFrame Native Preview' : 'NeuralFrame Native';
const {setup,portable} = require('./native-checksums.cjs').names(pkg.version);

async function checksum(file) {
  const hash = createHash('sha256');
  for await (const chunk of fs.createReadStream(file)) hash.update(chunk);
  return hash.digest('hex') + '  ' + path.basename(file) + '\n';
}

async function packageWindows(entries, buffers, metadata) {
  const targets = process.argv.includes('--portable') ? ['portable'] : ['nsis','portable'];
  const installer = await acquire(pins.bootstrapper);
  const staging = fs.mkdtempSync(path.join(dist,'native-nsis-'));
  try {
    const app = path.join(staging,'app');
    const output = path.join(staging,'output');
    for (const [name, file] of entries) {
      const dest = path.join(app,name);
      fs.mkdirSync(path.dirname(dest),{recursive:true});
      fs.copyFileSync(file,dest,fs.constants.COPYFILE_EXCL);
    }
    for (const [name, bytes] of buffers)
      fs.writeFileSync(path.join(app,name),bytes,{flag:'wx'});
    fs.copyFileSync(installer,path.join(app,'runtime',bootstrapper),fs.constants.COPYFILE_EXCL);
    fs.renameSync(path.join(app,'NeuralFrame.exe'),path.join(app,productName+'.exe'));
    const manifest=path.join(app,'runtime','build.json');
    if (pkg.distribution.channel==='independent' && /^\d+\.\d+\.\d+$/.test(pkg.version)) {
      // Do not point ZIPs, prereleases or the legacy installer at this channel.
      metadata.updates='windows-native';
    }
    fs.writeFileSync(manifest,JSON.stringify(metadata,null,2),{flag:'wx'});
    // Isolate the build configuration so the legacy publisher, resources and
    // update manifests cannot be inherited, even on an official build agent.
    const projectDir = path.join(staging,'project');
    fs.mkdirSync(projectDir);
    const {version,author,description,homepage,license} = pkg;
    fs.writeFileSync(path.join(projectDir,'package.json'),JSON.stringify({
      name:'neuralframe-native',version,author,description,homepage,license
    }));
    const icon = path.join(root,pkg.build.win.icon);
    await build({
      projectDir, prepackaged:app, publish:'never',
      targets:Platform.WINDOWS.createTarget(targets,Arch.x64),
      config:{
        appId:require('../src-tauri/tauri.conf.json').identifier,
        productName, electronVersion:pkg.devDependencies.electron,
        directories:{output}, compression:pkg.build.compression, publish:null,
        win:{icon},
        portable:{...pkg.build.portable,artifactName:portable},
        nsis:{...pkg.build.nsis,artifactName:setup,shortcutName:productName,
          packElevateHelper:false,differentialPackage:false,
          installerIcon:icon,uninstallerIcon:icon,installerHeaderIcon:icon,
          include:path.join(root,pkg.build.nsis.include)}
      }
    });
    const sums = [];
    for (const name of targets.includes('nsis') ? [setup,portable] : [portable]) {
      const file = path.join(dist,name);
      const source = path.join(output,name);
      const digest = await checksum(source);
      fs.renameSync(source,file);
      fs.writeFileSync(file+'.sha256',digest);
      sums.push(digest);
      console.log(digest.trim());
    }
    require('./native-checksums.cjs').update(dist,pkg.version,sums);
  } finally {
    if (path.dirname(staging)===dist && path.basename(staging).startsWith('native-nsis-'))
      fs.rmSync(staging,{recursive:true,force:true,maxRetries:6,retryDelay:200});
  }
}
module.exports={packageWindows};
