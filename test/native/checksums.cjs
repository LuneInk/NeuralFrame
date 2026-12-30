'use strict';
const test=require('node:test');
const assert=require('node:assert/strict');
const fs=require('node:fs');
const path=require('node:path');
const os=require('node:os');
const {names,update,verify}=require('../../scripts/native-checksums.cjs');

const version='1.2.3';
const sum='a'.repeat(64), changed='b'.repeat(64);
const setup='NeuralFrame-1.2.3-x64-Setup.exe';
const portable='NeuralFrame-1.2.3-x64-Portable.exe';
const zip='NeuralFrame-1.2.3-x64-Standalone.zip';
test('only 1.1.0 bridges the original Rust updater filenames',()=>{
  assert.deepEqual(names('1.1.0'),{
    setup:'NeuralFrame-1.1.0-Native-Setup-x64.exe',
    portable:'NeuralFrame-1.1.0-Native-Portable-x64.exe',
    standalone:'NeuralFrame-1.1.0-x64-Standalone.zip'
  });
  assert.deepEqual(names(version),{setup,portable,standalone:zip});
  assert.equal(names('1.1.1').portable,'NeuralFrame-1.1.1-x64-Portable.exe');
});
function fixture(t){
  const dir=fs.mkdtempSync(path.join(os.tmpdir(),'nf-native-sums-'));
  t.after(()=>fs.rmSync(dir,{recursive:true,force:true}));
  return {dir,file:path.join(dir,'SHA256SUMS.txt')};
}

test('native builds refresh their own release entries and preserve other editions',t=>{
  const {dir,file}=fixture(t);
  const legacy=sum+' *NeuralFrame-1.2.3-Setup-x64.exe\r\n# Other editions\r\n'+
    sum+'  NeuralFrame-1.2.3-Source.zip\r\n';
  fs.writeFileSync(file,legacy+sum+' *'+setup+'\r\n'+sum+'  '+setup+'\r\n');
  assert.throws(()=>verify(dir,setup,sum),/duplicate/);
  update(dir,version,[sum+'  '+zip]);
  update(dir,version,[changed+'  '+setup+'\n',sum+'  '+portable+'\n']);
  assert.equal(fs.readFileSync(file,'utf8'),legacy+sum+'  '+zip+'\r\n'+changed+'  '+setup+'\r\n'+sum+'  '+portable+'\r\n');
  verify(dir,zip,sum);
  verify(dir,setup,changed);
  verify(dir,portable,sum);
  assert.throws(()=>verify(dir,setup,sum),/mismatched/);
  update(dir,version,[changed+'  '+portable]);
  verify(dir,setup,changed);
  verify(dir,portable,changed);
  assert.deepEqual(fs.readdirSync(dir),['SHA256SUMS.txt']);
});

test('invalid release inputs and oversized or linked manifests stay untouched',t=>{
  const {dir,file}=fixture(t);
  const entry=sum+'  '+setup;
  for(const entries of [[],['bad  '+setup],[entry,entry],[sum+'  ../escape.exe'],[sum+'  NeuralFrame-1.2.3-Setup-x64.exe']])
    assert.throws(()=>update(dir,version,entries));
  assert.equal(fs.existsSync(file),false);
  const old='#'.repeat(65535);
  fs.writeFileSync(file,old);
  assert.throws(()=>update(dir,version,[entry]),/too large/);
  assert.equal(fs.readFileSync(file,'utf8'),old);
  fs.writeFileSync(file,'original');
  const alias=path.join(dir,'keep.txt');
  fs.linkSync(file,alias);
  assert.throws(()=>update(dir,version,[entry]),/Unexpected/);
  assert.equal(fs.readFileSync(alias,'utf8'),'original');
  assert.equal(fs.readFileSync(file,'utf8'),'original');
});
