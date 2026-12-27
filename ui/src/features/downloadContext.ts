import { createContext } from "react";
import type { QueueItem, Transfer, createTransferProgress } from "../transferProgress";

export const DownloadContext = createContext<{
  transferProgress: ReturnType<typeof createTransferProgress>;
  activeKey: string | null;
  cancelling: boolean;
  cancel: () => void;
  requestDiscard: (target: Transfer) => void;
  queueItems: QueueItem[];
  removeQueued: (key: string) => void;
  downloadRuntime: (id: string, cached: boolean) => Promise<boolean>;
} | null>(null);
