export type SidebarNavKey = "ArrowDown" | "ArrowUp" | "Home" | "End";

export interface SidebarKeyInput {
  key: string;
  altKey?: boolean;
  ctrlKey?: boolean;
  metaKey?: boolean;
}

/**
 * Compute the next focused/selected index for the vertical primary navigation tablist.
 * Returns -1 when the key event should not move navigation focus.
 */
export function nextSidebarTabIndex(
  event: SidebarKeyInput,
  currentIndex: number,
  total: number,
): number {
  if (total < 2 || currentIndex < 0 || currentIndex >= total) return -1;
  if (event.altKey || event.ctrlKey || event.metaKey) return -1;
  switch (event.key) {
    case "Home":
      return 0;
    case "End":
      return total - 1;
    case "ArrowUp":
      return currentIndex === 0 ? total - 1 : currentIndex - 1;
    case "ArrowDown":
      return currentIndex === total - 1 ? 0 : currentIndex + 1;
    default:
      return -1;
  }
}
