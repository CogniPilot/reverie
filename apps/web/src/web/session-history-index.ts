/** Adapter for the native past-session snapshot. Search applies the owner filter when it reads. */
import { nativeOffice, type NativeHistoryIndex } from '../owner-auth/native-module.js';

export interface HistorySessionIndexItem {
  sessionId: string;
  name: string;
  workingDir: string;
  claudeSessionId?: string;
  timestamp: number;
  owner?: string;
  live: boolean;
}

interface HistorySessionIndexSnapshot {
  items: HistorySessionIndexItem[];
  updatedAt: number;
}

export interface MergedSessionLike {
  sessionId: string;
  name?: string;
  workingDir?: string;
  claudeSessionId?: string;
  createdAt?: number;
  lastActivityAt?: number;
}

let index: NativeHistoryIndex | undefined;
let refresher: (() => Promise<void>) | null = null;

function cache(): NativeHistoryIndex {
  return index ??= new (nativeOffice().OfficeHistoryIndex)();
}

export function buildHistorySessionIndexItems(
  merged: MergedSessionLike[],
  ownerById: Map<string, string | undefined>,
  liveIds: Set<string>,
): HistorySessionIndexItem[] {
  const items: HistorySessionIndexItem[] = JSON.parse(nativeOffice().officeProjectHistoryIndex(
    JSON.stringify(merged), JSON.stringify(Array.from(ownerById)), JSON.stringify(Array.from(liveIds)),
  ));
  return items.map((item) => ({ ...item, owner: item.owner, claudeSessionId: item.claudeSessionId }));
}

export function setHistorySessionIndex(items: HistorySessionIndexItem[], now = Date.now()): void {
  cache().replace(JSON.stringify(items), now);
}

export function getHistorySessionIndex(): HistorySessionIndexSnapshot {
  return JSON.parse(cache().snapshot());
}

export function isHistorySessionIndexStale(now = Date.now(), ttlMs?: number): boolean {
  return cache().isStale(now, ttlMs);
}

export function setHistoryIndexRefresher(fn: (() => Promise<void>) | null): void {
  refresher = fn;
}

export function ensureHistorySessionIndexFresh(now = Date.now()): void {
  const refresh = refresher;
  if (!refresh) return;
  const snapshot = cache();
  const claim = snapshot.beginRefresh(now);
  if (!claim) return;

  try {
    void refresh()
      .catch(() => {
        // Keep the last snapshot available and let the next search retry.
      })
      .finally(() => snapshot.finishRefresh(claim));
  } catch {
    snapshot.finishRefresh(claim);
  }
}

export function resetHistorySessionIndex(): void {
  index = undefined;
  refresher = null;
}
