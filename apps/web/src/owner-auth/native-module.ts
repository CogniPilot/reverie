import { realpathSync } from 'node:fs';
import { createRequire } from 'node:module';
import { delimiter, dirname, join, resolve } from 'node:path';
import { isExecutableRegularFile } from '../utils/cli-executable-resolver.js';
import { ownerNativeBinary } from './native-store.js';
import type { BoardPermissionFlags, EffectiveBoardPermissions } from '../board-permissions.js';
import type { NativePendingDeliveries } from '../chatroom-pending-delivery.js';
import type { ChatMessage, ChatRoom } from '../chatroom-store.js';

export interface OfficeRoute {
  method: string;
  matched?: string;
  path?: string;
  acceptsHtml: boolean;
}

export interface OfficeRequest {
  route: OfficeRoute;
  caller: string;
  capability: boolean;
  sameOrigin: boolean;
  upgrade: boolean;
  adminGrant: boolean;
  delegatedHire: boolean;
}

export interface OfficeRoomObservation {
  members: { sessionId: string; role: string; agentAdded: boolean }[];
  archived: boolean;
}

export type SessionObservation = 'known' | 'related' | 'coordinated' | 'keeper' | 'upward';

export type CredentialSource = 'worker' | 'browser' | 'service' | 'parent';

export type CredentialEvidence =
  | { kind: 'absent' | 'refused' }
  | { kind: 'session' | 'service'; subject: string }
  | { kind: 'browser'; limited: boolean; restricted: boolean };

type ReadSessionId = (id: string) => string | undefined;

export interface OfficeChatSender {
  kind: string;
  id?: string;
}

export interface OfficeChatMessage {
  id: string;
  at: number;
  from: OfficeChatSender;
  deleted: boolean;
}

export interface OfficeChatCursor {
  messageId: string;
  at: number;
}

export interface NativeChatCursors {
  load(): Promise<void>;
  flush(): Promise<void>;
  get(session: string, room: string): OfficeChatCursor | null | undefined;
  board(session: string): { at: number; versions: string[] } | null | undefined;
  seen(session: string, room: string, timeline: { id: string; at: number }[], received: string[]): boolean;
  digestRoom(session: string, room: string, mark: OfficeChatCursor, tiedAfter?: string): boolean;
  digestBoard(session: string, at: number, versions: string[]): boolean;
  forget(session?: string, room?: string): void;
}

export interface OfficeHistoryFacts {
  verified: boolean;
  agent: boolean;
  parentHeader: boolean;
  serviceHeader: boolean;
  ownRoom: boolean;
  personalDm: boolean;
}

export interface NativeChatWindow {
  live: string[];
  limit: number;
  selected: Array<{ id: string; data: string; week?: string; messageIds: string[]; messageRows: Uint8Array; visibleIds?: string[] }>;
}

export interface NativeChatDatabase {
  dispatch(request: string): string;
  syncWindow(window: NativeChatWindow): string;
  commitJournaled(archive: NativeChatArchive, window: NativeChatWindow, at: number, defaultWeek: string): string;
  recoverJournal(archive: NativeChatArchive, week: string, at: number): Promise<string>;
  close(): void;
}

export interface NativeChatArchive {
  append(week: string, lines: string[]): void;
  appendLegacy(batches: string): Promise<string>;
  sweep(day: string, week: string): Promise<string>;
}

export interface NativeChatRegistry {
  get(id: string): ChatRoom | undefined | null;
  values(): ChatRoom[];
  insert(room: ChatRoom): void;
  remove(id: string): boolean;
  reconcile(rooms: ChatRoom[]): Array<[ChatRoom, ChatRoom]>;
  directory(request: string): unknown;
  exact(key: ExactReadKey, session: object | undefined, history: () => ChatMessage | undefined): unknown;
  historyPage(roomId: string, request: ChatHistoryRequest): NativeChatHistoryPage;
}

export interface ChatHistoryRequest {
  unread: boolean;
  exactSession: boolean;
  sinceProvided: boolean;
  since?: number;
  limit?: number;
  reader?: string;
  seen?: OfficeChatCursor;
  historyAfter?: number;
}

export type NativeChatHistoryPage =
  | { kind: 'page'; messages: ChatMessage[]; more: boolean }
  | { kind: 'exact-session-required' | 'invalid-unread-limit' };

export interface ExactReadKey {
  sessionId: string;
  roomId: string;
  messageId: string;
}

export interface ExactReadBinding {
  session?: object;
  employeeId?: string;
}

type ExactReadPurpose = 'notice' | 'begin' | 'finish';
type ExactReadVerdict = 'verified' | 'missing' | 'binding' | 'changed';

interface NativeChatReads {
  issue(key: ExactReadKey, binding: ExactReadBinding, content: string, now: number): string | null | undefined;
  check(request: { key: ExactReadKey; token: string; purpose: ExactReadPurpose; now: number },
    binding: ExactReadBinding, snapshot: () => string, clock: () => number): ExactReadVerdict;
  releaseAck(token: string): void;
  clear(): void;
}

export interface NativeEmployeeCaller { readonly index: number }
export interface NativeJournalReply { status: number; body: string }
export interface NativeJournalRequest { refusal(): NativeJournalReply | null | undefined }

interface NativeWorkerRequest {
  binding(): string;
  matches(binding: string): boolean;
  current(selected: () => string | undefined, observe: () => string | undefined): boolean;
  currentIssuer(observe: () => string | undefined): boolean;
}

export interface NativeSelectedWorker {
  binding(): {
    employeeId: string;
    sessionId: string;
    sessionGeneration: number;
    owner: undefined;
    containerId: string;
    credentialId: string;
  };
  live(terminal: {
    sessionId: string;
    ownerPresent: boolean;
    containerId?: string;
    operationId?: string;
    dispatchHeld: boolean;
    continuationCurrent: boolean;
    inputHeld: boolean;
    paneExited: boolean;
    originalPreparing: boolean;
    hasProcess: boolean;
    stopped: boolean;
  }): boolean;
}

interface NativeBoxedPublication {
  providerReady(): boolean;
  selectedWorker(): NativeSelectedWorker | null | undefined;
}

export interface NativeDockerSource {
  launchDigest(): string;
  providerDigest(): string;
  legacyMatches(original: string): boolean;
}

export interface NativeBoardRead {
  status: number;
  body: string;
}

export interface NativeBoardDecision {
  fields(): NativeBoardRead;
  apply(decisions: string, actor: string): NativeBoardRead;
}

export interface NativeBoardCardCommand {
  fields(): NativeBoardRead;
  detail(id: string): NativeBoardRead;
  authorize(observations: string): NativeBoardRead;
  apply(current: string, observations: string): NativeBoardRead;
}

export interface NativeBoardIssues {
  projection(roster: string, now: number): string;
  openAssignments(employee: string): string;
  resumeAssignment(employee: string): string;
  issue(id: string): string | null | undefined;
  exact(id: string): NativeBoardRead;
  list(query: string, roster: string, member?: string): NativeBoardRead;
  ownerIds(roster: string): string;
}

export interface NativeBoardRevision {
  takeLoadedView(): string | null | undefined;
  next(expected?: number): { revision?: number; error?: string };
  prepare(wire: string): Promise<NativeBoardDraft>;
}

interface NativeBoardDraft {
  problem(): { status: number; message: string } | null | undefined;
  publish(): Promise<NativeBoardRevision>;
}

export interface NativeWorkerCredentials {
  issue(binding: string): string;
  present(request: string): NativeWorkerRequest | null | undefined;
  matchesDigest(binding: string, digest: string): boolean;
  close(): void;
}

export interface NativeWorkerKey {
  readonly instanceId: string;
  credentials(): NativeWorkerCredentials;
  recoveryKey(): { instanceId: string; key: string };
  current(): boolean;
  sameOnDisk(): boolean;
  stamp(): string;
  close(): void;
}

interface EmployeeObservation {
  id: string;
  session: string;
  owner?: string;
  stopped: boolean;
  vacation: boolean;
  migrating: boolean;
}

export interface NativeEmployeeJournal {
  close(): void;
  save(encoded: string, read: (encodedTarget: string) => string | undefined): string;
  importLegacy(encoded: string): string;
  read(encoded: string, observe: (encodedTarget: string) => string | undefined): string;
  agent(caller: NativeEmployeeCaller, request: NativeJournalRequest, now: number,
    observe: (encodedTarget: string) => string | undefined): NativeJournalReply;
  agentBrief(caller: NativeEmployeeCaller, request: NativeJournalRequest, name: string, now: number,
    renderedAt: number, resume: () => string | undefined): NativeJournalReply;
}

interface OfficeModule {
  OwnerSessions: new () => { dispatch(request: string): string };
  OfficeChatRegistry: new () => NativeChatRegistry;
  OfficeChatCursors: new (file?: string, digest?: boolean) => NativeChatCursors;
  OfficeChatReads: new () => NativeChatReads;
  OfficeChatArchive: new (directory: string) => NativeChatArchive;
  OfficeChatDatabase: { open(file: string): NativeChatDatabase };
  officeChatDatabaseImport(json: string, archive: string, destination: string): string;
  officeChatDatabaseRebuild(archive: string, destination: string): string;
  officeChatJournalAudit(directory: string, plainOnly: boolean, standingOnly: boolean): string;
  officeJournalDraft(encoded: string): string | undefined;
  officeJournalRequest(encoded: string): NativeJournalRequest;
  officeAdmitEmployee(request: {
    session?: string; parent?: string; servicePresent: boolean; owner?: string;
    separateWorkspace: boolean; username: string; admin: boolean;
  }, terminal: { id: string; owner?: string; pid?: number; exited: boolean },
    company: readonly EmployeeObservation[]): NativeEmployeeCaller | null | undefined;
  OfficeEmployeeJournal: { open(file: string): NativeEmployeeJournal };
  officeChatDatabaseCheck(file: string): Promise<string>;
  officeChatDatabaseBackup(source: string, destination: string): Promise<string>;
  OfficePendingDeliveries: { open(file: string, recover: boolean): NativePendingDeliveries };
  OfficeWorkerCredentials: new (instanceId: string, key: Uint8Array) => NativeWorkerCredentials;
  officeDockerDigest(wire: string): string;
  officeBoxedPublication(employee: string, row: string): NativeBoxedPublication | null | undefined;
  officeDockerRecipeFields(): string[];
  officeDockerSource(employee: string, saved: string, protocol: string): NativeDockerSource;
  officeDockerRecipeDigest(wire: string, profile?: string): string;
  officeNativeThreadRead(profile: string, state: string): string | null | undefined;
  officeNativeThreadLaunch(profile: string, state: string, target: string): string;
  officeNativeRebootSelection(state: string, protocol: string): string | null | undefined;
  OfficeBoardIssues: { open(wire: string): NativeBoardIssues };
  officeLoadBoard(path: string): Promise<NativeBoardRevision>;
  officeBoardIssue(operation: 'create' | 'edit', body: string, mayPlan: boolean): NativeBoardCardCommand;
  officeBoardTrack(body: string): NativeBoardCardCommand;
  officeBoardDecision(operation: string, body: string): NativeBoardDecision;
  officeBoardDecisionKeys(decisions: string): NativeBoardRead;
  officeBoardDecisionExact(decisions: string, id: string, revision: number, owner: boolean): NativeBoardRead;
  officeBoardCardNote(current: string, note: string, actor: string): NativeBoardRead;
  OfficeWorkerRequest: abstract new (...args: never[]) => NativeWorkerRequest;
  OfficeWorkerKey: { open(path: string): NativeWorkerKey; readonly prototype: NativeWorkerKey };
  admitOfficeRequest(input: OfficeRequest): unknown;
  admitLimitedRequest(route: OfficeRoute, restricted: boolean, mixedIdentity: boolean, sameOrigin: boolean, upgrade: boolean): unknown;
  classifyOfficeRoute(route: OfficeRoute): unknown;
  isOfficeAppPage(route: OfficeRoute): boolean;
  officeRouteMatches(group: string, method: string, route?: string): boolean;
  officeAdminRoutes(): string[];
  officeStatusPage(): string;
  officeChatRoomAccess(canSeeCompany: boolean, agent: boolean, joined: boolean, publicRoom: boolean): unknown;
  officeChatRoomCommand(request: string): string;
  officeChatInteraction(request: string): string;
  officeChatPollOpen(closed: boolean, expires: number | undefined, now: number): boolean;
  officeChatPinnedIndices(times: Array<number | null>): number[];
  officeChatNormalizeIcon(raw: string): string | null | undefined;
  officeAgentAvatarUrl(raw: string): boolean;
  officeChatPreparePost(request: string, text: string, observe: (encodedTarget: string) => string | undefined):
    { envelope: string; text?: string };
  officeChatAppendAudit(file: string, record: string): Promise<string>;
  officeOwnerAppendAudit(file: string, request: string): Promise<string>;
  officeChatMutateMessage(file: string, request: string): Promise<string>;
  officeChatOwnerHistory(facts: OfficeHistoryFacts): boolean;
  officeChatRecent(times: number[], since?: number, limit?: number): number[];
  officeChatUnread(messages: OfficeChatMessage[], session: string, cursor?: OfficeChatCursor, limit?: number): { indices: number[]; more: boolean };
  officeChatCrossing(messages: OfficeChatMessage[], cursor: string, from: OfficeChatSender, after?: number):
    { count: number; latest: number[] } | null | undefined;
  officeCaller(read: (source: CredentialSource) => CredentialEvidence): unknown;
  officeRelated(caller: string, target: string, recorded: ReadSessionId): boolean;
  officeCoordinated(caller: string, target: string, rooms: OfficeRoomObservation[]): boolean;
  officeUpward(caller: string, target: string, recorded: ReadSessionId, predecessor: ReadSessionId,
    rooms: () => OfficeRoomObservation[]): boolean;
  officeEmployeeListed(employee: string | undefined, eligible: readonly string[]): boolean;
  officeSessionAccess(caller: string, target: string | undefined, input: boolean,
    observe: (observation: SessionObservation, id: string) => boolean): unknown;
  officeBoardCoordinator(session: string, rooms: OfficeRoomObservation[]): boolean;
  officeBoardPermissions(flags: BoardPermissionFlags | undefined, coordinator: boolean): EffectiveBoardPermissions;
}

const requireAddon = createRequire(import.meta.url);
let binding: OfficeModule | undefined;

export function nativeOffice(): OfficeModule {
  if (binding) return binding;
  const backend = ownerNativeBinary();
  const executable = backend.includes('/') ? resolve(backend) : (process.env.PATH ?? '').split(delimiter)
    .map(directory => resolve(directory, backend)).find(isExecutableRegularFile);
  if (!executable) throw new Error('The installed Office authority module is unavailable');
  const root = dirname(dirname(realpathSync(executable)));
  const candidate = requireAddon(join(root, 'lib', 'owner-sessions.node')) as Partial<OfficeModule>;
  for (const name of [
    'OwnerSessions', 'admitOfficeRequest', 'admitLimitedRequest', 'classifyOfficeRoute',
    'isOfficeAppPage', 'officeRouteMatches', 'officeAdminRoutes', 'officeStatusPage', 'officeCaller',
    'officeRelated', 'officeCoordinated', 'officeUpward', 'officeEmployeeListed', 'officeSessionAccess',
    'officeBoardCoordinator', 'officeBoardPermissions',
    'OfficeWorkerCredentials', 'OfficeWorkerRequest', 'OfficeWorkerKey', 'officeDockerDigest', 'officeBoxedPublication',
    'officeDockerRecipeFields', 'officeDockerSource', 'officeDockerRecipeDigest', 'officeNativeThreadRead',
    'officeNativeThreadLaunch', 'officeNativeRebootSelection',
    'OfficeBoardIssues', 'officeLoadBoard', 'officeBoardIssue', 'officeBoardTrack', 'officeBoardDecision', 'officeBoardDecisionKeys', 'officeBoardDecisionExact', 'officeBoardCardNote',
    'officeChatRoomAccess', 'officeChatRoomCommand', 'officeChatPreparePost', 'officeChatAppendAudit', 'officeChatMutateMessage',
    'officeOwnerAppendAudit',
    'officeChatInteraction', 'officeChatPollOpen', 'officeChatPinnedIndices',
    'officeChatNormalizeIcon', 'officeAgentAvatarUrl',
    'officeChatOwnerHistory',
    'officeChatRecent', 'officeChatUnread', 'officeChatCrossing',
    'OfficePendingDeliveries',
    'OfficeChatDatabase', 'officeChatDatabaseCheck', 'officeChatDatabaseBackup',
    'officeChatDatabaseImport', 'officeChatDatabaseRebuild', 'officeChatJournalAudit',
    'officeJournalDraft', 'officeJournalRequest', 'officeAdmitEmployee', 'OfficeEmployeeJournal',
    'OfficeChatArchive', 'OfficeChatRegistry', 'OfficeChatReads', 'OfficeChatCursors',
  ] as const) {
    if (typeof candidate[name] !== 'function') throw new Error('Invalid native Office authority module');
  }
  binding = candidate as OfficeModule;
  return binding;
}
