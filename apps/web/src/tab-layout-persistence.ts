/**
 * @fileoverview Owner-scoped tab-layout persistence and legacy migration primitives.
 *
 * This module is deliberately independent of routes and runtime managers. Callers
 * provide persisted/live session facts plus saved webviews in server-store order.
 */

import { nativeOffice } from './owner-auth/native-module.js';
import { TabLayoutValidationError, type TabLayout, type TabRefMetadata } from './tab-layout.js';

export const SINGLE_USER_LAYOUT_OWNER = '@single';

export interface TabLayoutSessionRecord {
  id: string;
  owner?: string;
  createdAt: number;
  parentSessionId?: string;
}

export interface TabLayoutWebviewRecord {
  id: string;
  owner?: string;
}

export interface TabLayoutMigrationInput {
  owner: string;
  layouts?: Readonly<Record<string, TabLayout>>;
  sessionOrder?: readonly string[];
  persistedSessions: readonly TabLayoutSessionRecord[];
  liveSessions: readonly TabLayoutSessionRecord[];
  /** Saved webviews in authoritative server-store order. */
  webviews: readonly TabLayoutWebviewRecord[];
  deletedWebviewId?: string;
  /** Required only when creating a layout, making migration deterministic in tests. */
  updatedAt?: string;
}

export interface TabLayoutMigrationResult {
  layout: TabLayout;
  layouts: Record<string, TabLayout>;
  created: boolean;
  metadata: TabRefMetadata[];
}

export interface OwnerTabLayoutPublication {
  owner: string;
  previous: TabLayout | null;
  next: TabLayout;
  metadata: readonly TabRefMetadata[];
  excludedSessionIds?: readonly string[];
}

export interface TabLayoutPublication {
  owners: readonly OwnerTabLayoutPublication[];
  preferred?: readonly string[];
}

export interface TabLayoutOrderProjection {
  sessionOrder: string[];
  changedOwnerOrders: Record<string, string[]>;
  globalChanged: boolean;
}

export function previewTabLayoutOrder(
  latest: readonly string[],
  publication: TabLayoutPublication
): TabLayoutOrderProjection {
  return JSON.parse(nativeOffice().officePreviewTabLayoutOrder(JSON.stringify(latest), JSON.stringify(publication))) as
    TabLayoutOrderProjection;
}

/** Resolve the persistence key without accepting an owner key from a client. */
export function ownerLayoutKey(username?: string): string {
  return username || SINGLE_USER_LAYOUT_OWNER;
}

function observedSession({ id, owner, createdAt, parentSessionId }: TabLayoutSessionRecord): TabLayoutSessionRecord {
  return { id, owner, createdAt, parentSessionId };
}

/**
 * Normalize an existing layout or import a legacy flat order. The native
 * projection also returns the facts used to choose and place its tabs.
 */
export function normalizeOrMigrateOwnerTabLayout(input: TabLayoutMigrationInput): TabLayoutMigrationResult {
  const { layouts, owner } = input;
  const current = layouts && Object.hasOwn(layouts, owner) ? layouts[owner] : undefined;
  try {
    const snapshot = {
      owner,
      current,
      sessionOrder: input.sessionOrder,
      persistedSessions: input.persistedSessions.map(observedSession),
      liveSessions: input.liveSessions.map(observedSession),
      webviews: input.webviews.map(({ id, owner }) => ({ id, owner })),
      deletedWebviewId: input.deletedWebviewId,
      updatedAt: input.updatedAt ?? (current ? undefined : new Date().toISOString()),
    };
    const plan = JSON.parse(nativeOffice().officePrepareOwnerTabLayout(JSON.stringify(snapshot))) as
      Omit<TabLayoutMigrationResult, 'layouts'>;
    return { ...plan, layouts: { ...layouts, [owner]: plan.layout } };
  } catch (error) {
    throw new TabLayoutValidationError(error instanceof Error ? error.message : 'Invalid tab layout snapshot');
  }
}
