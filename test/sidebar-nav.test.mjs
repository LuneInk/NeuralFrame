import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { nextSidebarTabIndex } from '../ui/src/sidebarNav.ts';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const read = (rel) => fs.readFileSync(path.join(root, rel), 'utf8');

test('nextSidebarTabIndex handles vertical arrows, Home, End, wrapping, and modifier keys', () => {
  assert.equal(nextSidebarTabIndex({ key: 'ArrowDown' }, 0, 7), 1);
  assert.equal(nextSidebarTabIndex({ key: 'ArrowDown' }, 5, 7), 6);
  assert.equal(nextSidebarTabIndex({ key: 'ArrowDown' }, 6, 7), 0);
  assert.equal(nextSidebarTabIndex({ key: 'ArrowUp' }, 0, 7), 6);
  assert.equal(nextSidebarTabIndex({ key: 'ArrowUp' }, 3, 7), 2);
  assert.equal(nextSidebarTabIndex({ key: 'Home' }, 4, 7), 0);
  assert.equal(nextSidebarTabIndex({ key: 'End' }, 0, 7), 6);

  // Horizontal keys, unrelated keys, modifier chords, and invalid bounds are ignored.
  assert.equal(nextSidebarTabIndex({ key: 'ArrowRight' }, 0, 7), -1);
  assert.equal(nextSidebarTabIndex({ key: 'ArrowLeft' }, 0, 7), -1);
  assert.equal(nextSidebarTabIndex({ key: 'Tab' }, 0, 7), -1);
  assert.equal(nextSidebarTabIndex({ key: 'ArrowDown', altKey: true }, 0, 7), -1);
  assert.equal(nextSidebarTabIndex({ key: 'ArrowDown', ctrlKey: true }, 0, 7), -1);
  assert.equal(nextSidebarTabIndex({ key: 'ArrowDown', metaKey: true }, 0, 7), -1);
  assert.equal(nextSidebarTabIndex({ key: 'ArrowDown' }, -1, 7), -1);
  assert.equal(nextSidebarTabIndex({ key: 'ArrowDown' }, 0, 1), -1);
});

test('App sidebar unifies all 7 tabs in one vertical tablist with roving tabIndex and keyboard handler', () => {
  const appSource = read('ui/src/App.tsx');
  assert.match(appSource, /tabIndex=\{active \? 0 : -1\}/, 'Sidebar tabs must use roving tabIndex');
  assert.match(
    appSource,
    /className="nav-tabs"[\s\S]*?role="tablist"[\s\S]*?aria-orientation="vertical"[\s\S]*?onKeyDown=\{[\s\S]*?nextSidebarTabIndex[\s\S]*?<div className="nav-primary">[\s\S]*?renderNavItem\(settingsPage, page\)/,
    'Primary items and Settings must share one vertical tablist with keyboard navigation',
  );
  assert.doesNotMatch(
    appSource,
    /<div className="nav-primary"[^>]*role="tablist"/,
    'role="tablist" must not leave settingsPage outside the tablist',
  );
});

test('GameBrowser uses a short search placeholder and keeps the EXE hint in its tooltip', () => {
  const browserSource = read('ui/src/features/GameBrowser.tsx');
  const controlsSource = read('ui/src/TextFields.tsx');
  const en = JSON.parse(read('ui/src/locales/en.json'));

  assert.match(
    browserSource,
    /<LibrarySearch[^>]*label=\{t\("搜索游戏"\)\}[^>]*placeholder=\{t\("搜索游戏"\)\}[^>]*tooltip=\{t\("搜索游戏名称、别名或 EXE 文件名"\)\}/,
    'GameBrowser search must use short placeholder and keep EXE explanation in tooltip',
  );
  assert.match(controlsSource, /"data-tooltip": tooltip/, 'LibrarySearch must forward tooltip as data-tooltip');
  assert.equal(en['搜索游戏'], 'Search games');
  assert.match(en['搜索游戏名称、别名或 EXE 文件名'], /EXE/);
});

test('Toolbar search fields and buttons share responsive height variables and sidebar labels scale with font size', () => {
  const styles = read('ui/src/styles.css');
  const libraryCss = read('ui/src/features/Library.css');

  assert.match(styles, /\.home-tools\s*\{[^}]*--toolbar-control-height:/);
  assert.match(styles, /\.home-tools \.library-search\s*\{[^}]*height:\s*var\(--toolbar-control-height\)\s*!important/);
  assert.match(styles, /\.home-tools > button\s*\{[^}]*height:\s*var\(--toolbar-control-height\)\s*!important/);

  assert.match(libraryCss, /\.component-toolbar\s*\{[^}]*--toolbar-control-height:/);
  assert.match(libraryCss, /\.component-toolbar \.library-search\s*\{[^}]*height:\s*var\(--toolbar-control-height\)\s*!important/);
  assert.match(libraryCss, /\.component-toolbar \.library-actions button\s*\{[^}]*height:\s*var\(--toolbar-control-height\)\s*!important/);

  assert.match(styles, /\.nav-item\s*\{[^}]*font-size:\s*clamp\([^)]*rem[^)]*\)/);
  assert.match(styles, /\.nav-item\s*\{[^}]*--item-height:\s*clamp\([^)]*rem[^)]*\)/);
  assert.match(styles, /\.nav-item > span:not\(\[data-glass-highlight\]\)\s*\{[^}]*max-width:\s*calc\(100% - 4px\)/);
  assert.doesNotMatch(styles, /\.nav-item > span\s*\{[^}]*max-width:/);
});
