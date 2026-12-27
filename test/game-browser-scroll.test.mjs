import test from "node:test";
import assert from "node:assert/strict";
import {
  buildListLayoutKey,
  isRowVisibleInScroll,
  shouldSkipReactivationReveal,
} from "../ui/src/features/gameBrowserScroll.ts";

function fakeRow(connected = true) {
  return { isConnected: connected };
}

test("isRowVisibleInScroll respects sticky search bar occlusion, container bottom, and 1px tolerance", () => {
  const container = { top: 40, bottom: 540, height: 500 };
  const stickyBottom = 96;

  assert.equal(isRowVisibleInScroll(container, { top: 96, bottom: 160, height: 64 }, stickyBottom), true);
  assert.equal(isRowVisibleInScroll(container, { top: 476, bottom: 540, height: 64 }, stickyBottom), true);
  assert.equal(isRowVisibleInScroll(container, { top: 95.4, bottom: 159.4, height: 64 }, stickyBottom), true);
  assert.equal(isRowVisibleInScroll(container, { top: 476.6, bottom: 540.6, height: 64 }, stickyBottom), true);

  // Occluded behind the sticky search bar
  assert.equal(isRowVisibleInScroll(container, { top: 80, bottom: 144, height: 64 }, stickyBottom), false);
  assert.equal(isRowVisibleInScroll(container, { top: 40, bottom: 104, height: 64 }, stickyBottom), false);

  // Clipped below scroll viewport
  assert.equal(isRowVisibleInScroll(container, { top: 500, bottom: 564, height: 64 }, stickyBottom), false);
  assert.equal(isRowVisibleInScroll(container, { top: 600, bottom: 664, height: 64 }, stickyBottom), false);

  // Hidden / collapsed geometry
  assert.equal(isRowVisibleInScroll({ top: 0, bottom: 0, height: 0 }, { top: 96, bottom: 160, height: 64 }, stickyBottom), false);
  assert.equal(isRowVisibleInScroll(container, { top: 96, bottom: 96, height: 0 }, stickyBottom), false);
  assert.equal(isRowVisibleInScroll({ top: 40, bottom: 90, height: 50 }, { top: 50, bottom: 80, height: 30 }, 96), false);
});

test("shouldSkipReactivationReveal skips only unchanged pure reactivations at top of scroll", () => {
  const rowA = fakeRow(true);
  const rowB = fakeRow(true);
  const baseSnapshot = {
    selected: "D:/Games/A",
    row: rowA,
    inView: true,
    atTop: true,
    scrollTop: 0,
    viewportWidth: 1280,
    viewportHeight: 800,
    fontSize: "14px",
    listWidth: "290px",
    layoutKey: "0|3|0|0|0|:3",
  };
  const baseCheck = {
    selected: "D:/Games/A",
    row: rowA,
    reactivated: true,
    viewportWidth: 1280,
    viewportHeight: 800,
    fontSize: "14px",
    listWidth: "290px",
    layoutKey: "0|3|0|0|0|:3",
  };

  assert.equal(shouldSkipReactivationReveal(baseSnapshot, baseCheck), true);
  assert.equal(shouldSkipReactivationReveal(null, baseCheck), false);
  assert.equal(shouldSkipReactivationReveal(baseSnapshot, { ...baseCheck, reactivated: false }), false);
  assert.equal(shouldSkipReactivationReveal(baseSnapshot, { ...baseCheck, selected: "D:/Games/B" }), false);
  assert.equal(shouldSkipReactivationReveal(baseSnapshot, { ...baseCheck, row: rowB }), false);
  assert.equal(shouldSkipReactivationReveal({ ...baseSnapshot, row: fakeRow(false) }, { ...baseCheck, row: fakeRow(false) }), false);

  // Scrolled list or long list scrolled down before hiding (display:none resets scrollTop to 0)
  assert.equal(shouldSkipReactivationReveal({ ...baseSnapshot, inView: false }, baseCheck), false);
  assert.equal(shouldSkipReactivationReveal({ ...baseSnapshot, atTop: false, scrollTop: 640 }, baseCheck), false);

  // Window resize, font-scale change, sidebar width change, or filter/list layout change
  assert.equal(shouldSkipReactivationReveal(baseSnapshot, { ...baseCheck, viewportWidth: 960 }), false);
  assert.equal(shouldSkipReactivationReveal(baseSnapshot, { ...baseCheck, viewportHeight: 600 }), false);
  assert.equal(shouldSkipReactivationReveal(baseSnapshot, { ...baseCheck, fontSize: "18px" }), false);
  assert.equal(shouldSkipReactivationReveal(baseSnapshot, { ...baseCheck, listWidth: "340px" }), false);
  assert.equal(shouldSkipReactivationReveal(baseSnapshot, { ...baseCheck, layoutKey: "1|3|0|0|0|:3" }), false);
});

test("buildListLayoutKey detects selection slot, grouping, and filter panel changes", () => {
  const ungrouped = [{ name: "", games: [{ dir: "a" }, { dir: "b" }, { dir: "c" }] }];
  const reordered = [{ name: "", games: [{ dir: "b" }, { dir: "a" }, { dir: "c" }] }];
  const grouped = [
    { name: "Steam", games: [{ dir: "a" }, { dir: "b" }] },
    { name: "Epic", games: [{ dir: "c" }] },
  ];
  const rest = { expanded: false, filtersVisible: false, activeChipCount: 0 };

  const key0 = buildListLayoutKey(ungrouped, "a", rest);
  assert.equal(buildListLayoutKey(ungrouped, "a", rest), key0);
  assert.notEqual(buildListLayoutKey(reordered, "a", rest), key0);
  assert.notEqual(buildListLayoutKey(grouped, "a", rest), key0);
  assert.notEqual(buildListLayoutKey(ungrouped, "a", { ...rest, expanded: true }), key0);
  assert.notEqual(buildListLayoutKey(ungrouped, "a", { ...rest, filtersVisible: true }), key0);
  assert.notEqual(buildListLayoutKey(ungrouped, "a", { ...rest, activeChipCount: 1 }), key0);
});
