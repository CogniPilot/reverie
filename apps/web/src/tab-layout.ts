/**
 * @fileoverview Framework-independent tab layout model.
 *
 * Callers provide owner-scoped session/webview metadata. This module deliberately
 * has no dependency on session runtime, persistence, routes, or browser state.
 */

import { nativeOffice } from './owner-auth/native-module.js';
import { sessionOrderStrings } from './session-order.js';

export const {
  groups: MAX_TAB_GROUPS,
  nameUnits: MAX_TAB_GROUP_NAME_LENGTH,
  refs: MAX_TAB_REFS,
} = nativeOffice().officeTabLayoutLimits();

export type TabRefKind = 'session' | 'webview';

export interface TabRef {
  kind: TabRefKind;
  id: string;
  placement?: 'manual';
  /**
   * Pinned to the vertical rail's Focus section. The browser draws a SHORTCUT to
   * the ref there; the ref itself stays in its group, so the flag never moves
   * anything and nothing that moves a ref may drop it. Only `true` is stored:
   * an unfocused ref carries no key at all.
   */
  focus?: true;
}

export interface TabGroup {
  id: string;
  name: string;
  refs: TabRef[];
}

export interface TabLayout {
  version: number;
  groups: TabGroup[];
  ungrouped: TabRef[];
  updatedAt: string;
}

/** Owner and lineage facts supplied by the server or browser integration. */
export interface TabRefMetadata {
  kind: TabRefKind;
  id: string;
  /** False for missing, foreign-owned, or otherwise invalid refs. */
  ownerValid: boolean;
  /** False when the owner is not permitted to see/store this ref. */
  visible: boolean;
  /** Stable creation/sibling order. Ties fall back to kind and id. */
  order: number;
  /** Session-only lineage hint. Ignored for webviews. */
  parentSessionId?: string;
}

export interface TabMoveTarget {
  /** Null denotes the real ungrouped container. */
  groupId: string | null;
  /** Zero-based insertion index after removing the moved block. */
  index: number;
}

export interface CreateTabGroupInput {
  id: string;
  name: string;
  index?: number;
}

export interface VisibleTabProjectionOptions {
  liveSessionIds: ReadonlySet<string>;
  openWebviewIds: ReadonlySet<string>;
  collapsedGroupIds?: ReadonlySet<string>;
  highlighted?: TabRef;
}

export class TabLayoutValidationError extends Error {
  constructor(message: string) {
    super(message);
    this.name = 'TabLayoutValidationError';
  }
}

const keyOf = (ref: Pick<TabRef, 'kind' | 'id'>): string => `${ref.kind}\u0000${ref.id}`;

function parseNonEmptyString(value: unknown, label: string): string {
  if (typeof value !== 'string' || value.length === 0) {
    throw new TabLayoutValidationError(`${label} must be a non-empty string`);
  }
  return value;
}

function parseName(value: unknown, label: string): string {
  if (typeof value !== 'string') throw new TabLayoutValidationError(`${label} must be a string`);
  const trimmed = value.trim();
  if (trimmed.length === 0 || trimmed.length > MAX_TAB_GROUP_NAME_LENGTH) {
    throw new TabLayoutValidationError(`${label} must be 1-${MAX_TAB_GROUP_NAME_LENGTH} trimmed characters`);
  }
  return trimmed;
}

function readNativeLayout<T = TabLayout>(project: () => string): T {
  try {
    return JSON.parse(project()) as T;
  } catch (error) {
    throw new TabLayoutValidationError(error instanceof Error ? error.message : 'Invalid tab layout');
  }
}

/** Validate and defensively clone a layout. Group names are normalized by trimming. */
export function validateTabLayout(input: unknown): TabLayout {
  return readNativeLayout(() => nativeOffice().officeValidateTabLayout(JSON.stringify(input) ?? 'null', false));
}

type TabLayoutEdit =
  | { status: 'conflict'; layout: TabLayout }
  | { status: 'accepted'; layout: TabLayout };

export function reviewTabLayoutEdit(
  current: TabLayout,
  baseVersion: number,
  desired: unknown,
  metadata: readonly TabRefMetadata[]
): TabLayoutEdit {
  const decision = readNativeLayout<TabLayoutEdit | { status: 'unowned'; ref: TabRef }>(() =>
    nativeOffice().officeReviewTabLayoutEdit(
      JSON.stringify(current),
      baseVersion,
      JSON.stringify(desired) ?? 'null',
      JSON.stringify(metadata)
    )
  );
  if (decision.status === 'unowned') {
    throw new TabLayoutValidationError(`ref is not owned by layout owner: ${decision.ref.kind}:${decision.ref.id}`);
  }
  return decision;
}

export function stageTabLayoutVersion(next: TabLayout, updatedAt: string, baseVersion?: number): TabLayout {
  return readNativeLayout(() =>
    nativeOffice().officeStageTabLayoutVersion(JSON.stringify(next), updatedAt, baseVersion)
  );
}

interface LocatedRef {
  ref: TabRef;
  container: string | null;
}

function locations(layout: TabLayout): LocatedRef[] {
  const result: LocatedRef[] = [];
  for (const group of layout.groups) {
    for (const ref of group.refs) result.push({ ref, container: group.id });
  }
  for (const ref of layout.ungrouped) result.push({ ref, container: null });
  return result;
}

/**
 * Reconcile a layout against owner-valid metadata and session lineage.
 * First stored occurrence wins; missing valid refs append to ungrouped.
 */
export function normalizeTabLayout(input: TabLayout, metadata: readonly TabRefMetadata[]): TabLayout {
  return readNativeLayout(() =>
    nativeOffice().officeReconcileTabLayout(JSON.stringify(input) ?? 'null', JSON.stringify(metadata))
  );
}

export function applyLegacySessionRank(
  input: TabLayout,
  requestedOrder: readonly string[],
  metadata: readonly TabRefMetadata[],
  appendUnlisted = false
): TabLayout {
  return readNativeLayout(() =>
    nativeOffice().officeRankSessionTabs(
      JSON.stringify(input) ?? 'null',
      JSON.stringify(metadata),
      sessionOrderStrings(requestedOrder),
      appendUnlisted
    )
  );
}

function cloneForEdit(input: TabLayout): TabLayout {
  return validateTabLayout(input);
}

function boundedIndex(index: number, length: number, label: string): number {
  if (!Number.isSafeInteger(index) || index < 0 || index > length) {
    throw new TabLayoutValidationError(`${label} index must be between 0 and ${length}`);
  }
  return index;
}

export function createGroup(input: TabLayout, group: CreateTabGroupInput): TabLayout {
  const layout = cloneForEdit(input);
  if (layout.groups.length >= MAX_TAB_GROUPS)
    throw new TabLayoutValidationError(`cannot exceed ${MAX_TAB_GROUPS} groups`);
  const id = parseNonEmptyString(group.id, 'group.id');
  if (layout.groups.some((entry) => entry.id === id)) throw new TabLayoutValidationError(`duplicate group id: ${id}`);
  const index = boundedIndex(group.index ?? layout.groups.length, layout.groups.length, 'group');
  const groups = [...layout.groups];
  groups.splice(index, 0, { id, name: parseName(group.name, 'group.name'), refs: [] });
  return { ...layout, groups };
}

export function renameGroup(input: TabLayout, groupId: string, name: string): TabLayout {
  const layout = cloneForEdit(input);
  if (!layout.groups.some((group) => group.id === groupId))
    throw new TabLayoutValidationError(`unknown group: ${groupId}`);
  return {
    ...layout,
    groups: layout.groups.map((group) =>
      group.id === groupId ? { ...group, name: parseName(name, 'group.name') } : group
    ),
  };
}

export function deleteGroup(input: TabLayout, groupId: string): TabLayout {
  const layout = cloneForEdit(input);
  const group = layout.groups.find((entry) => entry.id === groupId);
  if (!group) throw new TabLayoutValidationError(`unknown group: ${groupId}`);
  return {
    ...layout,
    groups: layout.groups.filter((entry) => entry.id !== groupId),
    ungrouped: [...layout.ungrouped, ...group.refs.map((ref) => ({ ...ref }))],
  };
}

export function reorderGroup(input: TabLayout, groupId: string, index: number): TabLayout {
  const layout = cloneForEdit(input);
  const from = layout.groups.findIndex((group) => group.id === groupId);
  if (from < 0) throw new TabLayoutValidationError(`unknown group: ${groupId}`);
  const groups = [...layout.groups];
  const [group] = groups.splice(from, 1);
  groups.splice(boundedIndex(index, groups.length, 'group'), 0, group);
  return { ...layout, groups };
}

function mapRef(input: TabLayout, target: TabRef, transform: (ref: TabRef) => TabRef): TabLayout {
  const layout = cloneForEdit(input);
  let found = false;
  const apply = (ref: TabRef): TabRef => {
    if (keyOf(ref) !== keyOf(target)) return ref;
    found = true;
    return transform(ref);
  };
  const result = {
    ...layout,
    groups: layout.groups.map((group) => ({ ...group, refs: group.refs.map(apply) })),
    ungrouped: layout.ungrouped.map(apply),
  };
  if (!found) throw new TabLayoutValidationError(`unknown ref: ${target.kind}:${target.id}`);
  return result;
}

export function setManualPlacement(input: TabLayout, target: TabRef, manual: boolean): TabLayout {
  if (!manual) {
    throw new TabLayoutValidationError('manual placement can only be cleared through followParent');
  }
  return mapRef(input, target, (ref) => ({ ...ref, placement: 'manual' }));
}

/** Pin `target` to the Focus section, or unpin it. Moves nothing; idempotent both ways. */
export function setTabFocus(input: TabLayout, target: TabRef, focused: boolean): TabLayout {
  return mapRef(input, target, ({ focus: _focus, ...ref }) => (focused ? { ...ref, focus: true } : ref));
}

export function followParent(input: TabLayout, target: TabRef, metadata: readonly TabRefMetadata[]): TabLayout {
  return readNativeLayout(() =>
    nativeOffice().officeFollowTabParent(JSON.stringify(input), JSON.stringify(metadata), target.kind, target.id)
  );
}

export function moveRef(
  input: TabLayout,
  target: TabRef,
  destination: TabMoveTarget,
  metadata: readonly TabRefMetadata[]
): TabLayout {
  return readNativeLayout(() =>
    nativeOffice().officeMoveTab(
      JSON.stringify(input), JSON.stringify(metadata), target.kind, target.id, destination.index, destination.groupId ?? undefined
    )
  );
}

export function placeCreatedTab(
  input: TabLayout,
  metadata: readonly TabRefMetadata[],
  id: string,
  follow: boolean,
  groupId?: string
): TabLayout {
  return readNativeLayout(() =>
    nativeOffice().officePlaceCreatedTab(JSON.stringify(input), JSON.stringify(metadata), id, follow, groupId)
  );
}

/**
 * Remove explicitly deleted session parents and pin their direct inherited
 * children at their current stored positions so a later reused ID cannot adopt them.
 */
export function materializeOrphans(
  input: TabLayout,
  removedParentIds: readonly string[],
  metadata: readonly TabRefMetadata[]
): TabLayout {
  return readNativeLayout(() =>
    nativeOffice().officeMaterializeTabOrphans(JSON.stringify(input) ?? 'null', JSON.stringify(metadata), [...removedParentIds])
  );
}

/** Session-only compatibility order; collapse and webviews do not affect it. */
export function flattenOwnerSessionOrder(input: TabLayout): string[] {
  return locations(validateTabLayout(input))
    .map((item) => item.ref)
    .filter((ref): ref is TabRef & { kind: 'session' } => ref.kind === 'session')
    .map((ref) => ref.id);
}

/** Locally renderable order used by tab painting and Alt-number consumers. */
export function flattenVisibleRefs(input: TabLayout, options: VisibleTabProjectionOptions): TabRef[] {
  const layout = validateTabLayout(input);
  const collapsed = options.collapsedGroupIds ?? new Set<string>();
  const renderable = (ref: TabRef): boolean =>
    ref.kind === 'session' ? options.liveSessionIds.has(ref.id) : options.openWebviewIds.has(ref.id);
  const highlightedKey = options.highlighted ? keyOf(options.highlighted) : undefined;
  const result: TabRef[] = [];
  for (const group of layout.groups) {
    for (const ref of group.refs) {
      if (!renderable(ref)) continue;
      if (collapsed.has(group.id) && keyOf(ref) !== highlightedKey) continue;
      result.push({ ...ref });
    }
  }
  for (const ref of layout.ungrouped) if (renderable(ref)) result.push({ ...ref });
  return result;
}
