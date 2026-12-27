export type BoxRect = {
  top: number;
  bottom: number;
  height: number;
};

export type RevealSnapshot = {
  selected: string;
  row: HTMLElement | null;
  inView: boolean;
  atTop: boolean;
  scrollTop: number;
  viewportWidth: number;
  viewportHeight: number;
  fontSize: string;
  listWidth: string;
  layoutKey: string;
};

export type RevealCheck = {
  selected: string;
  row: HTMLElement;
  reactivated: boolean;
  viewportWidth: number;
  viewportHeight: number;
  fontSize: string;
  listWidth: string;
  layoutKey: string;
};

/**
 * Returns true when `rowRect` fits vertically inside `containerRect` beneath
 * any sticky header (`stickyBottom`), within `tolerance` CSS pixels.
 */
export function isRowVisibleInScroll(
  containerRect: BoxRect,
  rowRect: BoxRect,
  stickyBottom = containerRect.top,
  tolerance = 1,
): boolean {
  if (containerRect.height <= 0 || rowRect.height <= 0) return false;
  const visibleTop = Math.max(containerRect.top, stickyBottom);
  const visibleBottom = containerRect.bottom;
  if (visibleBottom <= visibleTop) return false;
  return rowRect.top >= visibleTop - tolerance && rowRect.bottom <= visibleBottom + tolerance;
}

/**
 * On pure reactivation (`active: false -> true`) with the exact same selected
 * row, skip both `scrollIntoView()` and synchronous geometry reads when we
 * already confirmed the row sat in view at `scrollTop === 0` (so hiding the
 * page slot via `display: none` could not reset its scroll offset) and neither
 * viewport, font scale, list width, scroll position, nor list layout changed.
 */
export function shouldSkipReactivationReveal(
  previous: RevealSnapshot | null,
  current: RevealCheck,
): boolean {
  if (!current.reactivated || !previous || !previous.inView || !previous.atTop) return false;
  if (previous.selected !== current.selected || previous.row !== current.row) return false;
  if (!current.row.isConnected) return false;
  return (
    previous.viewportWidth === current.viewportWidth &&
    previous.viewportHeight === current.viewportHeight &&
    previous.fontSize === current.fontSize &&
    previous.listWidth === current.listWidth &&
    previous.layoutKey === current.layoutKey
  );
}

/** Compact layout signature capturing order, grouping, selection slot, and filter UI state. */
export function buildListLayoutKey(
  groups: readonly { name: string; games: readonly { dir: string }[] }[],
  selected: string,
  options: { expanded: boolean; filtersVisible: boolean; activeChipCount: number },
): string {
  let selectedIndex = -1;
  let count = 0;
  const groupSummary: string[] = [];
  for (const group of groups) {
    groupSummary.push(`${group.name}:${group.games.length}`);
    for (const game of group.games) {
      if (game.dir === selected && selectedIndex < 0) selectedIndex = count;
      count++;
    }
  }
  return [
    selectedIndex,
    count,
    options.expanded ? 1 : 0,
    options.filtersVisible ? 1 : 0,
    options.activeChipCount,
    groupSummary.join(","),
  ].join("|");
}
