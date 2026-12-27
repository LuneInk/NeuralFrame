import { startTransition, useEffect, useMemo, useState } from "react";
import { getBridge } from "../bridge";
import { errorText } from "../gameIdentity";

export function useRestoreStatus(
  dir: string,
  active: boolean,
  revision: number,
  refreshToken: number,
) {
  // Each activation starts with restore disabled, even when revisiting the
  // same folder. Invalidating the request never schedules a hidden render.
  const request = useMemo(
    () => active && dir ? { dir, revision, refreshToken } : null,
    [dir, active, revision, refreshToken],
  );
  const [result, setResult] = useState<{
    request: NonNullable<typeof request>;
    canRestore: boolean;
    error?: string;
  }>();
  useEffect(() => {
    if (!request) return;
    let current = true;
    const read = async () => {
      try {
        const { canRestore } = await getBridge().restoreStatus(request.dir);
        if (current) startTransition(() => setResult({ request, canRestore }));
      } catch (error) {
        if (current) setResult({ request, canRestore: false, error: errorText(error) });
      }
    };
    void read();
    return () => { current = false; };
  }, [request]);
  return result?.request === request ? result : undefined;
}
