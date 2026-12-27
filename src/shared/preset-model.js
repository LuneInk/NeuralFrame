'use strict';

// Shared by the draft editor and the portable preset validator. Keep the
// editor independent of the import/export schema and runtime package list.
function normalizePresetModel(input, pinned = false) {
  const next = {...input};
  if (next.neuralMode === 'oct2026_faster') {
    next.neuralMode = 'latest_compatible';
    if (!pinned && next.neuralModelId === undefined) next.neuralModelId = '310.8.SF-v2';
  }
  if (next.neuralModelId === '310.9.16-oct2026') next.neuralModelId = '310.8.SF-v2';
  if (!pinned && next.neuralMode === 'legacy' && next.neuralModelId === undefined) next.neuralModelId = '310.8.0-RTX40';
  return next;
}

module.exports = {normalizePresetModel};
