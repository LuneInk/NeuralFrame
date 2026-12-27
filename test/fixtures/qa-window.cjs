'use strict';
const {BrowserWindow} = require('electron');
const path = require('node:path');

module.exports = function createQaWindow(preload) {
  const offscreen = process.env.NEURALFRAME_QA_OFFSCREEN === '1';
  // Chromium can show an empty placeholder on Windows even in offscreen mode.
  // Do not steal focus or intercept clicks while automated tests call show().
  const background = offscreen && process.platform === 'win32';
  // Electron's offscreen compositor sends pointer input to the iframe
  // element instead of its isolated renderer. Keep the native window
  // invisible on Windows while exercising real child-frame hit testing.
  const nativeFrame = background && process.env.NEURALFRAME_QA_SANDBOXED_PREVIEW === '1';
  const win = new BrowserWindow({
    show:false, width:1280, height:900, skipTaskbar:offscreen,
    ...(background && {opacity:0, focusable:false}),
    webPreferences:{
      preload:path.join(__dirname, preload), contextIsolation:true, nodeIntegration:false,
      offscreen:offscreen && !nativeFrame, backgroundThrottling:!offscreen,
      ...(process.env.NEURALFRAME_QA_NO_WEBGL === '1' && {webgl:false}),
    },
  });
  if (background) win.setIgnoreMouseEvents(true);
  return win;
};
