'use strict';

const path = require('node:path');

function isLocalPath(file, platform = process.platform) {
  if (typeof file !== 'string' || !file || /[\x00-\x1f]/.test(file) || /^[\\/]{2}/.test(file)) return false;
  if (platform !== 'win32') return path.posix.isAbsolute(file);
  // Drive-qualified paths only. A rooted path, a device name and a UNC share
  // can all pass path.win32.isAbsolute(). Also exclude alternate data streams.
  return /^[a-z]:[\\/]/i.test(file) && !file.slice(2).includes(':');
}

function fromWindow(event, window, entry) {
  if (!window || window.isDestroyed()) return false;
  const contents = window.webContents;
  if (!contents || contents.isDestroyed() || event?.sender !== contents) return false;
  const frame = event.senderFrame;
  return !!frame && frame === contents.mainFrame && frame.url === entry;
}

function desktopIpc(transport, window, entry, authorize) {
  return {
    handle(channel, handler) {
      transport.handle(channel, (event, ...args) => {
        if (!fromWindow(event, window(), entry)) throw Error('Invalid desktop IPC sender');
        authorize(channel, args);
        return handler(event, ...args);
      });
    }
  };
}

function restrictDesktop(app, session) {
  app.on('web-contents-created', (_event, contents) => {
    contents.on('will-attach-webview', event => event.preventDefault());
  });
  session.setPermissionCheckHandler(() => false);
  session.setPermissionRequestHandler((_contents, _permission, respond) => respond(false));
}

module.exports = { isLocalPath, fromWindow, desktopIpc, restrictDesktop };
