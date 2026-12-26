/**
 * @fileoverview Owner-scoped authoritative tab-layout coordination.
 *
 * This is the single mutation boundary between the pure layout model, persisted
 * state, live sessions, saved webviews, and SSE. Lifecycle callers describe one
 * completed server action; this service performs at most one versioned write.
 */
import type { AppliedTabLayout, StaleSession, StateStore } from './state-store.js';
import { nativeOffice } from './owner-auth/native-module.js';
import {
  materializeOrphans,
  placeCreatedTab,
  normalizeTabLayout,
  reviewTabLayoutEdit,
  stageTabLayoutVersion,
  TabLayoutValidationError,
  type TabLayout,
  type TabRefMetadata,
} from './tab-layout.js';
import {
  normalizeOrMigrateOwnerTabLayout,
  previewTabLayoutOrder,
  type OwnerTabLayoutPublication,
  SINGLE_USER_LAYOUT_OWNER,
  type TabLayoutMigrationInput,
  type TabLayoutSessionRecord,
  type TabLayoutWebviewRecord,
} from './tab-layout-persistence.js';
import { SseEvent } from './web/sse-events.js';

export interface TabLayoutSessionLike {
  id: string;
  owner?: string;
  createdAt: number;
  parentSessionId?: string;
}

interface TabLayoutServiceDeps {
  store: Pick<
    StateStore,
    'getTabLayout' | 'getTabLayouts' | 'getSessions' | 'getSessionOrder' | 'commitTabLayoutProjection'
      | 'planStaleSessionCleanup' | 'confirmStaleSessionCleanup' | 'commitStaleSessionCleanup'
  >;
  sessions: ReadonlyMap<string, TabLayoutSessionLike>;
  sessionProtectsSavedRecord?(id: string): boolean;
  readWebviews(): Promise<readonly TabLayoutWebviewRecord[]>;
  broadcast(event: string, data: unknown): void;
  broadcastSessionOrder(change: SessionOrderProjectionChange): void;
  /**
   * The synced `spawnedTabsFollowParent` setting, read at every creation. Off (or
   * absent), a spawned session lands after its parent once and is hand-placed
   * from then on; on, it keeps following its parent until moved by hand.
   */
  childrenFollowParent?(): boolean | Promise<boolean>;
  now?: () => string;
}

export type TabLayoutPutResult = { status: 'updated'; layout: TabLayout } | { status: 'conflict'; layout: TabLayout };

export interface LegacyOrderActor {
  owner: string;
  isAdmin: boolean;
}

export interface SessionOrderProjectionChange {
  changedOwnerOrders: Record<string, string[]>;
  globalOrder: string[];
  globalChanged: boolean;
}

export interface LegacyOrderPutResult extends SessionOrderProjectionChange {
  order: string[];
}

export interface RemovedTabLayoutSession {
  id: string;
  owner?: string;
}

/** Where a newly created session asked to be placed. Advisory: an unknown group is ignored. */
export interface SessionPlacementHint {
  tabGroupId?: string;
}

/**
 * Adds the created session to the live map. Runs INSIDE the owner lock, so no
 * other layout mutation can observe (and commit) the session first; the returned
 * function undoes it when the layout write fails.
 */
export type RegisterCreatedSession = () => void | (() => void);

interface PreparedOwnerLayout {
  current: TabLayout | null;
  authoritative: TabLayout;
  metadata: TabRefMetadata[];
  needsReconciliationCommit: boolean;
}

const ownerOf = (record: { owner?: string }): string => record.owner ?? SINGLE_USER_LAYOUT_OWNER;
const sameLayout = (a: TabLayout, b: TabLayout): boolean => JSON.stringify(a) === JSON.stringify(b);
const sameOrder = (a: readonly string[], b: readonly string[]): boolean =>
  a.length === b.length && a.every((id, index) => id === b[index]);

export class TabLayoutService {
  private restorationState: 'pending' | 'complete' | 'failed' | 'skipped' = 'pending';
  private readonly ownerQueues = new Map<string, Promise<void>>();

  constructor(private readonly deps: TabLayoutServiceDeps) {}

  private async withOwner<T>(owner: string, task: () => Promise<T>): Promise<T> {
    const previous = this.ownerQueues.get(owner) ?? Promise.resolve();
    const run = previous.catch(() => undefined).then(task);
    const tail = run.then(
      () => undefined,
      () => undefined
    );
    this.ownerQueues.set(owner, tail);
    try {
      return await run;
    } finally {
      if (this.ownerQueues.get(owner) === tail) this.ownerQueues.delete(owner);
    }
  }

  /** Acquire multiple owner queues in stable order so overlapping bulk cleanups cannot deadlock. */
  private async withOwners<T>(owners: readonly string[], task: () => Promise<T>, index = 0): Promise<T> {
    if (index >= owners.length) return task();
    return this.withOwner(owners[index], () => this.withOwners(owners, task, index + 1));
  }

  markRestorationComplete(): void {
    this.restorationState = 'complete';
  }

  markRestorationFailed(): void {
    this.restorationState = 'failed';
  }

  markRestorationSkipped(): void {
    this.restorationState = 'skipped';
  }

  assertDeletionReady(): void {
    if (this.restorationState === 'complete' || this.restorationState === 'skipped') return;
    throw new Error(`Tab layout restoration is ${this.restorationState}; destructive deletion is unavailable`);
  }

  /** Repair/migrate every owner visible after startup restoration. */
  async reconcileAfterRestoration(): Promise<void> {
    if (this.restorationState !== 'complete') return;
    const { persisted, live } = this.sessionRecords();
    const webviews = await this.deps.readWebviews();
    const owners = new Set<string>();
    for (const record of [...persisted, ...live, ...webviews]) owners.add(ownerOf(record));
    for (const owner of owners) await this.get(owner);
  }

  private sessionRecords(): { persisted: TabLayoutSessionRecord[]; live: TabLayoutSessionRecord[] } {
    const persisted = Object.entries(this.deps.store.getSessions()).map(([id, record]) => ({
      id,
      owner: record.owner,
      createdAt: record.createdAt,
      parentSessionId: record.parentSessionId,
    }));
    const live = [...this.deps.sessions.values()].map((record) => ({
      id: record.id,
      owner: record.owner,
      createdAt: record.createdAt,
      parentSessionId: record.parentSessionId,
    }));
    return { persisted, live };
  }

  private async observations() {
    const { persisted, live } = this.sessionRecords();
    const webviews = await this.deps.readWebviews();
    return { persistedSessions: persisted, liveSessions: live, webviews };
  }

  private projectLayout(
    owner: string,
    current: TabLayout | null,
    observations: Pick<TabLayoutMigrationInput, 'persistedSessions' | 'liveSessions' | 'webviews'>,
    updatedAt?: string,
    deletedWebviewId?: string
  ) {
    return normalizeOrMigrateOwnerTabLayout({
      ...observations,
      owner,
      layouts: current ? { [owner]: current } : undefined,
      sessionOrder: current ? undefined : this.deps.store.getSessionOrder(),
      updatedAt,
      deletedWebviewId,
    });
  }

  private prepareCommit(baseVersion: number | undefined, next: TabLayout): TabLayout {
    return stageTabLayoutVersion(next, (this.deps.now ?? (() => new Date().toISOString()))(), baseVersion);
  }

  private publish(
    layouts: Readonly<Record<string, TabLayout>>,
    owners: readonly OwnerTabLayoutPublication[],
    preferred?: readonly string[]
  ): SessionOrderProjectionChange {
    return this.broadcastProjection(this.deps.store.commitTabLayoutProjection(layouts, { owners, preferred }));
  }

  private broadcastProjection(accepted: AppliedTabLayout): SessionOrderProjectionChange {
    const change: SessionOrderProjectionChange = {
      changedOwnerOrders: accepted.changedOwnerOrders,
      globalOrder: accepted.sessionOrder,
      globalChanged: accepted.globalChanged,
    };
    for (const [owner, layout] of Object.entries(accepted.layouts)) {
      this.deps.broadcast(SseEvent.TabLayoutChanged, { owner, version: layout.version });
    }
    if (Object.keys(change.changedOwnerOrders).length > 0 || change.globalChanged) {
      this.deps.broadcastSessionOrder(change);
    }
    return change;
  }

  private commit(
    owner: string,
    previous: TabLayout | null,
    next: TabLayout,
    metadata: readonly TabRefMetadata[],
    baseVersion = previous?.version
  ): TabLayout {
    const stored = this.prepareCommit(baseVersion, next);
    this.publish({ [owner]: stored }, [{ owner, previous, next: stored, metadata }]);
    return stored;
  }

  private async prepareUnlocked(owner: string): Promise<PreparedOwnerLayout> {
    const observations = await this.observations();
    const current = this.deps.store.getTabLayout(owner);
    const { layout: authoritative, metadata } = this.projectLayout(
      owner,
      current,
      observations,
      (this.deps.now ?? (() => new Date().toISOString()))()
    );
    return {
      current,
      authoritative,
      metadata,
      needsReconciliationCommit: !current || !sameLayout(current, authoritative),
    };
  }

  private async getUnlocked(
    owner: string,
    adjust?: (layout: TabLayout, metadata: readonly TabRefMetadata[]) => TabLayout,
    beforePublish: () => void = () => {}
  ): Promise<TabLayout> {
    const prepared = await this.prepareUnlocked(owner);
    const next = adjust ? adjust(prepared.authoritative, prepared.metadata) : prepared.authoritative;
    beforePublish();
    if (!prepared.needsReconciliationCommit && sameLayout(next, prepared.authoritative)) {
      const publication = {
        owner,
        previous: prepared.current,
        next: prepared.authoritative,
        metadata: prepared.metadata,
      };
      const latest = this.deps.store.getSessionOrder();
      if (previewTabLayoutOrder(latest, { owners: [publication] }).globalChanged) this.publish({}, [publication]);
      return prepared.authoritative;
    }
    return this.commit(owner, prepared.current, next, prepared.metadata);
  }

  async get(owner: string): Promise<TabLayout> {
    return this.withOwner(owner, () => this.getUnlocked(owner));
  }

  async put(owner: string, desired: unknown, baseVersion: number): Promise<TabLayoutPutResult> {
    return this.withOwner(owner, async () => {
      const prepared = await this.prepareUnlocked(owner);
      const edit = reviewTabLayoutEdit(prepared.authoritative, baseVersion, desired, prepared.metadata);
      if (edit.status === 'conflict') return edit;
      return {
        status: 'updated',
        layout: this.commit(
          owner,
          prepared.current,
          edit.layout,
          prepared.metadata,
          prepared.authoritative.version
        ),
      };
    });
  }

  async putLegacyOrder(actor: LegacyOrderActor, requested: readonly string[]): Promise<LegacyOrderPutResult> {
    return actor.isAdmin ? this.putAdminLegacyOrder(requested) : this.putOwnerLegacyOrder(actor.owner, requested);
  }

  private publishLegacyOrder(
    owners: readonly (PreparedOwnerLayout & { owner: string })[],
    order: readonly string[],
    knownSessions?: readonly string[]
  ): LegacyOrderPutResult {
    const request = JSON.stringify({
      owners,
      order,
      knownSessions,
      updatedAt: (this.deps.now ?? (() => new Date().toISOString()))(),
    });
    let planned: string;
    try {
      planned = nativeOffice().officePrepareLegacySessionOrder(request);
    } catch (error) {
      throw new TabLayoutValidationError(error instanceof Error ? error.message : 'Invalid session order');
    }
    const prepared = JSON.parse(planned) as {
      layouts: Record<string, TabLayout>;
      owners: OwnerTabLayoutPublication[];
      order?: string[];
      preferred?: string[];
    };
    const change = this.publish(prepared.layouts, prepared.owners, prepared.preferred);
    return { order: prepared.order ?? [...change.globalOrder], ...change };
  }

  private async putOwnerLegacyOrder(owner: string, requested: readonly string[]): Promise<LegacyOrderPutResult> {
    return this.withOwner(owner, async () => {
      const prepared = await this.prepareUnlocked(owner);
      return this.publishLegacyOrder([{ owner, ...prepared }], requested);
    });
  }

  private async putAdminLegacyOrder(requested: readonly string[]): Promise<LegacyOrderPutResult> {
    const discoverOwners = (): string[] => {
      const owners = new Set(Object.keys(this.deps.store.getTabLayouts()));
      const { persisted, live } = this.sessionRecords();
      for (const record of [...persisted, ...live]) owners.add(ownerOf(record));
      return [...owners].sort();
    };
    for (;;) {
      const owners = discoverOwners();
      const result = await this.withOwners(owners, async (): Promise<LegacyOrderPutResult | null> => {
        if (!sameOrder(owners, discoverOwners())) return null;
        const { persisted, live } = this.sessionRecords();
        const prepared: Array<PreparedOwnerLayout & { owner: string }> = [];
        for (const owner of owners) prepared.push({ owner, ...await this.prepareUnlocked(owner) });
        if (!sameOrder(owners, discoverOwners())) return null;
        return this.publishLegacyOrder(prepared, requested, [...persisted, ...live].map(({ id }) => id));
      });
      if (result) return result;
    }
  }

  /**
   * Reconcile one completed session creation into one versioned mutation.
   *
   * `placement.tabGroupId` puts the new session at the end of that group in the
   * same write. The group is looked up in THIS owner's layout only, so a group id
   * from another owner (or one deleted meanwhile) is simply not found and the
   * session keeps its normal placement: after its parent when it has one,
   * otherwise at the end of Ungrouped. An explicit group is a hand placement, so
   * a child session placed this way is marked `manual` and stops following.
   *
   * Whether a child placed by its lineage KEEPS following is the synced
   * `spawnedTabsFollowParent` setting, read here at creation: off (the default),
   * the child lands after its parent once and is marked `manual` in the same
   * write; on, it follows its parent until moved by hand. Flipping the setting
   * later leaves existing tabs as they are.
   */
  async sessionCreated(
    owner: string,
    sessionId?: string,
    placement: SessionPlacementHint = {},
    register?: RegisterCreatedSession,
    beforePublish: () => void = () => {}
  ): Promise<TabLayout> {
    return this.withOwner(owner, async () => {
      const follow = sessionId ? (await this.deps.childrenFollowParent?.()) === true : true;
      const rollback = register?.();
      try {
        const groupId = placement.tabGroupId;
        const adjust =
          sessionId && (groupId || !follow)
            ? (layout: TabLayout, metadata: readonly TabRefMetadata[]) =>
                placeCreatedTab(layout, metadata, sessionId, follow, groupId || undefined)
            : undefined;
        return await this.getUnlocked(owner, adjust, beforePublish);
      } catch (error) {
        if (typeof rollback === 'function') rollback();
        throw error;
      }
    });
  }

  /** Reconcile one completed saved-webview creation into one versioned mutation. */
  async webviewCreated(owner: string): Promise<TabLayout> {
    return this.get(owner);
  }

  async sessionsRemoved(removed: readonly RemovedTabLayoutSession[]): Promise<void> {
    if (this.restorationState !== 'complete' || removed.length === 0) return;
    const byOwner = new Map<string, string[]>();
    for (const item of removed) {
      const owner = ownerOf(item);
      const ids = byOwner.get(owner) ?? [];
      ids.push(item.id);
      byOwner.set(owner, ids);
    }
    const owners = [...byOwner.keys()].sort();
    await this.withOwners(owners, async () => {
      const publications: OwnerTabLayoutPublication[] = [];
      const updates: Record<string, TabLayout> = Object.create(null) as Record<string, TabLayout>;
      for (const owner of owners) {
        const ids = byOwner.get(owner) ?? [];
        const prepared = await this.prepareUnlocked(owner);
        const current = prepared.current;
        // Normalize and prune together so stale cleanup, orphan materialization,
        // and missing-ref repair remain one versioned server mutation.
        const next = normalizeTabLayout(
          materializeOrphans(prepared.authoritative, ids, prepared.metadata),
          prepared.metadata
        );
        const stored = current && !sameLayout(current, next) ? this.prepareCommit(current.version, next) : null;
        if (stored) updates[owner] = stored;
        publications.push({
          owner,
          previous: current,
          next: stored ?? next,
          metadata: prepared.metadata,
          excludedSessionIds: ids,
        });
      }
      if (publications.length > 0) this.publish(updates, publications);
    });
  }

  /**
   * Hold the owner mutation lock across an irreversible session deletion.
   * All failure-prone normalization happens before `action`; the prepared layout
   * commits only after the resource cleanup finishes.
   */
  async runSessionDeletion<T>(removed: readonly RemovedTabLayoutSession[], action: () => Promise<T>,
    beforePublish: () => void = () => {}): Promise<T> {
    // A failed restoration must not lock the user out of explicitly closing a
    // tab for the rest of the process lifetime: degrade to best-effort deletion
    // without layout coordination. Only the AUTOMATED stale sweep stays
    // fail-closed on 'failed' (runStaleSessionCleanup), because that one picks
    // its victims itself from state a failed restore may have left incomplete.
    if (this.restorationState === 'failed') return action();
    this.assertDeletionReady();
    if (this.restorationState === 'skipped' || removed.length === 0) return action();
    const owners = new Set(removed.map(ownerOf));
    if (owners.size !== 1) throw new Error('A session deletion transaction must contain exactly one owner');
    const owner = owners.values().next().value as string;
    const ids = removed.map((item) => item.id);
    return this.withOwner(owner, () => this.runSessionDeletionUnlocked(owner, ids, action, beforePublish));
  }

  /** The caller holds the owner lock across preparation, cleanup and publication. */
  private async runSessionDeletionUnlocked<T>(
    owner: string,
    ids: readonly string[],
    action: () => Promise<T>,
    beforePublish: () => void
  ): Promise<T> {
    const prepared = await this.prepareUnlocked(owner);
    const current = prepared.current;
    // Prepare while the soon-to-be-deleted sessions are still known, so
    // direct children can be materialized before their parent ref is removed.
    const next = materializeOrphans(prepared.authoritative, ids, prepared.metadata);
    const stored = current && !sameLayout(current, next) ? this.prepareCommit(current.version, next) : null;
    const result = await action();
    beforePublish();
    this.publish(stored ? { [owner]: stored } : {}, [
      {
        owner,
        previous: current,
        next: stored ?? next,
        metadata: prepared.metadata,
        excludedSessionIds: ids,
      },
    ]);
    return result;
  }

  /** Failed construction may roll back before startup layout reconciliation finishes. */
  async runFailedSessionRollback<T>(
    removed: RemovedTabLayoutSession,
    action: () => Promise<T>,
    beforePublish: () => void = () => {}
  ): Promise<T> {
    // The subject is one failed construction already registered by this server,
    // rather than a stale session inferred from incomplete startup observations.
    // Always prepare its projection under the same lock as registration, so a
    // concurrent startup transition cannot leave a removed session's tab behind.
    const owner = ownerOf(removed);
    return this.withOwner(owner, () => this.runSessionDeletionUnlocked(owner, [removed.id], action, beforePublish));
  }

  async runStaleSessionCleanup(readEmployeeIds: () => readonly string[]): Promise<StaleSession[]> {
    this.assertDeletionReady();
    const protectedIds = (rows: readonly StaleSession[] = []) => {
      const ids = new Set([...readEmployeeIds(), ...this.deps.sessions.keys()]);
      for (const row of rows) {
        if (this.deps.sessionProtectsSavedRecord?.(row.id)) ids.add(row.id);
      }
      return ids;
    };
    const store = this.deps.store;
    const observed = store.planStaleSessionCleanup(protectedIds());
    const candidates = observed.summaries();
    if (candidates.length === 0) return [];
    if (this.restorationState === 'skipped') {
      const excluded = protectedIds(candidates);
      const confirmed = store.confirmStaleSessionCleanup(observed, excluded);
      return store.commitStaleSessionCleanup(confirmed, excluded).cleaned;
    }
    const owners = [...new Set(candidates.map((row) => row.layoutOwner))].sort();
    return this.withOwners(owners, async () => {
      const webviews = await this.deps.readWebviews();
      const confirmed = store.confirmStaleSessionCleanup(observed, protectedIds(candidates));
      const rows = confirmed.summaries();
      if (rows.length === 0) return [];
      const persisted = Object.entries(store.getSessions()).map(([id, record]) => ({
        id,
        owner: record.owner,
        createdAt: record.createdAt,
        parentSessionId: record.parentSessionId,
      }));
      const confirmedByOwner = new Map<string, string[]>();
      for (const { id, layoutOwner } of rows) {
        const ids = confirmedByOwner.get(layoutOwner) ?? [];
        ids.push(id);
        confirmedByOwner.set(layoutOwner, ids);
      }

      const updates: Array<[string, TabLayout]> = [];
      const publications: OwnerTabLayoutPublication[] = [];
      const snapshot = { persistedSessions: persisted, liveSessions: [...this.deps.sessions.values()], webviews };
      for (const owner of owners) {
        const ids = confirmedByOwner.get(owner);
        if (!ids) continue;
        const current = store.getTabLayout(owner);
        const { layout: authoritative, metadata } = this.projectLayout(
          owner,
          current,
          snapshot,
          (this.deps.now ?? (() => new Date().toISOString()))()
        );
        let next = materializeOrphans(authoritative, ids, metadata);
        if (current && !sameLayout(current, next)) {
          next = this.prepareCommit(current.version, next);
          updates.push([owner, next]);
        }
        publications.push({ owner, previous: current, next, metadata, excludedSessionIds: ids });
      }
      const result = store.commitStaleSessionCleanup(confirmed, protectedIds(rows), {
        updates: Object.fromEntries(updates),
        publication: { owners: publications },
      });
      if (result.projection) this.broadcastProjection(result.projection);
      return result.cleaned;
    });
  }

  async webviewDeleted(owner: string, id: string): Promise<void> {
    // Same explicit-user-action escape hatch as runSessionDeletion: a failed
    // restore skips layout coordination instead of failing the delete.
    if (this.restorationState === 'failed') return;
    this.assertDeletionReady();
    if (this.restorationState === 'skipped') return;
    await this.withOwner(owner, async () => {
      const current = this.deps.store.getTabLayout(owner);
      if (!current) return;
      const { layout: next, metadata } = this.projectLayout(owner, current, await this.observations(), undefined, id);
      if (!sameLayout(current, next)) this.commit(owner, current, next, metadata);
    });
  }
}
