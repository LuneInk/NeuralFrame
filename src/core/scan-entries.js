'use strict';
const {fs} = require('./preview-fs');
const {physical,translate} = require('./native-engine');

class Entry {
  constructor(name, folder) {this.name=name;this.folder=folder;}
  isFile() {return !this.folder;}
  isDirectory() {return this.folder;}
}

// Only scanGame may discard irrelevant assets. The public walk() helper
// must continue returning every file to its other callers.
async function read(dir) {
  const native=physical(dir);
  if (!native) return fs.promises.readdir(dir,{withFileTypes:true});
  try {
    const {folders,files}=await native.gameEntries(dir);
    return [...folders.map(name=>new Entry(name,true)),...files.map(name=>new Entry(name,false))];
  } catch (error) {translate(error,dir);}
}
module.exports={read};
