import { useCallback, useLayoutEffect, useRef } from "react";

// Event handlers only. Publish the new implementation on commit so that a
// suspended render never leaks its draft state to the currently visible UI.
export function useStableEvent<Args extends unknown[], Result>(handler: (...args: Args) => Result) {
  const latest = useRef(handler);
  useLayoutEffect(() => { latest.current = handler; }, [handler]);
  return useCallback((...args: Args) => latest.current(...args), []);
}
