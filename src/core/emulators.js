'use strict';

// Emulator profiles are based on the MIT-licensed detection table used by
// DLSS5-Autopilot. An emulator is patched exactly like a game executable; the
// profile supplies the renderer choices that static PE imports cannot reveal.
// Source: https://github.com/Kizzuwatnaa/DLSS5-Autopilot/blob/main/core/emulators.py
const PROFILES = require('./scan-rules.json').emulators;

const BY_EXE = new Map(PROFILES.flatMap((profile) =>
  profile.exes.map((exe) => [exe.toLowerCase(), profile])));

const API_LABELS = {
  dxgi: 'DirectX 11/12',
  vulkan: 'Vulkan',
  opengl: 'OpenGL'
};

function profileFor(file) {
  const name = String(file || '').split(/[\\/]/).pop().toLowerCase();
  return BY_EXE.get(name) || null;
}

function apiChoices(profile) {
  return (profile ? profile.apis : []).map((api) => ({ api, label: API_LABELS[api] }));
}

module.exports = { PROFILES, profileFor, apiChoices, API_LABELS };
