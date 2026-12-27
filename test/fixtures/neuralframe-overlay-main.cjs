'use strict';
const { app, BrowserWindow } = require('electron');
const net = require('node:net');
const fs = require('node:fs');
const startBridge = require('../../src/overlay-bridge');
const preferences = require('../../src/overlay-preferences');

const userData = process.env.NEURALFRAME_QA_FLOW_PROFILE;
app.setPath('userData', userData);
app.whenReady().then(async () => {
  preferences.save(userData, {theme:'purple'});
  const bridge = await startBridge({BrowserWindow, userData, safeGraphics:process.env.NEURALFRAME_QA_SAFE_GRAPHICS === '1'});
  // The offscreen panel is created only when an add-on connects to this test profile.
  const [,port,token] = bridge.pipeName ? [] : fs.readFileSync(bridge.endpoint,'utf8').split(' ');
  const client = net.connect(bridge.pipeName || {host:'127.0.0.1',port:Number(port)});
  if (token) client.once('connect', () => client.write(token));
  client.on('error', error => { console.error(error); app.exit(1); });
  client.resume();
  app.once('before-quit', () => { client.destroy(); bridge.close(); });
}).catch(error => { console.error(error); app.exit(1); });
app.on('window-all-closed', () => app.quit());
