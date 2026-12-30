'use strict';
// Shared by the public index and the desktop release parser. Keep this file data-only.
const PROVIDERS = Object.freeze(Object.fromEntries(Object.entries(require('./component-sources.json')).map(([id,p]) => [id,
  Object.fromEntries(Object.entries(p).map(([key,v]) => [key,v?.pattern ? new RegExp(v.pattern,v.flags) : v]))
])));
module.exports={PROVIDERS};
