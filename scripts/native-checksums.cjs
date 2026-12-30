'use strict';
// Keep the two native installers discoverable by the updater when GitHub's
// API quota is exhausted. Other editions can share the same release manifest.
const fs=require('node:fs');
const path=require('node:path');
const {randomUUID}=require('node:crypto');
const limit=65536;
const manifest='SHA256SUMS.txt';

// 1.0.0's updater knows exactly two filenames. Keep them once, then move
// the architecture before the edition to avoid the 0.x Electron namespace.
function names(version) {
  const base='NeuralFrame-'+version+'-';
  const installer=kind=>version==='1.1.0'
    ? base+'Native-'+kind+'-x64.exe'
    : base+'x64-'+kind+'.exe';
  return {setup:installer('Setup'),portable:installer('Portable'),standalone:base+'x64-Standalone.zip'};
}

function read(directory) {
  const file=path.join(directory,manifest);
  const stat=fs.lstatSync(file,{throwIfNoEntry:false});
  if(!stat)return '';
  if(!stat.isFile() || stat.nlink!==1 || stat.size>limit)throw Error('Unexpected checksum manifest: '+file);
  return new TextDecoder('utf-8',{fatal:true}).decode(fs.readFileSync(file));
}

function update(directory,version,checksums){
  const allowed=new Set(Object.values(names(version)));
  const entries=new Map();
  for(const checksum of checksums) {
    const match=/^([0-9a-f]{64})  (\S+)$/.exec(checksum.trim());
    if(!match || !allowed.has(match[2]) || entries.has(match[2]))throw Error('Invalid native checksum entry');
    entries.set(match[2],checksum.trim());
  }
  if(!entries.size)throw Error('Empty native checksum update');
  const old=read(directory);
  const newline=old.includes('\r\n')?'\r\n':'\n';
  const lines=old?old.split(/\r?\n/):[];
  if(lines.at(-1)==='')lines.pop();
  // Preserve unrelated lines, including comments, legacy installers and
  // source archives. Replace a previous digest instead of appending duplicates.
  const kept=lines.filter(line=>{
    const match=/^\s*[a-fA-F0-9]{64}\s+\*?(\S+)\s*$/.exec(line);
    return !match || !entries.has(match[1]);
  });
  const next=[...kept,...entries.values()].join(newline)+newline;
  if(Buffer.byteLength(next)>limit)throw Error('Release checksum list is too large for the desktop updater');
  if(old===next)return;
  const file=path.join(directory,manifest);
  const pending=file+'.'+randomUUID()+'.tmp';
  try {
    fs.writeFileSync(pending,next,{flag:'wx'});
    if(read(directory)!==old)throw Error('Checksum list was edited while packaging');
    fs.renameSync(pending,file);
  }finally{fs.rmSync(pending,{force:true});}
}

function verify(directory,name,digest){
  const rows=read(directory).split(/\r?\n/).map(line=>line.trim().split(/\s+/))
    .filter(words=>words.length===2 && words[1].replace(/^\*/,'')===name);
  if(rows.length!==1 || rows[0][0].toLowerCase()!==digest)
    throw Error('Missing, duplicate or mismatched '+manifest+' entry for '+name);
}
module.exports={names,update,verify};
