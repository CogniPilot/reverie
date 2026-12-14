/** Shared-office humans. Each login reuses the existing password/2FA/session implementation. */
import { randomUUID } from 'node:crypto';
import type { BrowserInputIdentity } from '../browser-input-identity.js';
import { readFileSync } from 'node:fs';
import { readFile } from 'node:fs/promises';
import { dirname, join } from 'node:path';
import type { ServerResponse } from 'node:http';
import type { Socket } from 'node:net';
import { z } from 'zod';
import { writeCompanyStateFile } from '../company-store.js';
import { normalizeUsername } from '../user-store.js';
import { isMultiUserMode } from '../config/multiuser.js';
import { bootstrap, resetPassword } from './admin.js';
import { OwnerAuthStore } from './store.js';
import { sha256 } from './crypto.js';
import { changeOfficeBrowserAccess, dispatchAccountDevices, dispatchAccountStatus, dispatchOfficeBrowser, ownerIdentityInFront, releaseOfficeBrowserResponse, revokeOfficeBrowser, trackOfficeBrowserStream, type AccountReadProof, type OfficeBrowserView } from '../rust-front/owner-sessions.js';
import { ChannelSocket } from '../rust-front/channel-socket.js';
import { sendRosterChange, type OwnerMutationProof } from './native-account.js';
import type { BrowserRouteObservation } from './route-policy.js';
import {
  OwnerAuthService,
  OwnerAuthError,
  type BrowserAdmission,
  type OwnerAuthDeps,
  type HumanIdentity,
  type OwnerSession,
  type OwnerRegistrationIdentity,
} from './service.js';

const PersonSchema = z
  .object({
    id: z.string().uuid(),
    name: z.string().trim().min(1).max(80),
    role: z.enum(['owner', 'limited']),
    rooms: z.array(z.string().min(1).max(100)).max(50),
    disabled: z.boolean().default(false),
    readAt: z
      .record(z.string(), z.number().finite().nonnegative())
      .default({})
      .refine((v) => Object.keys(v).length <= 250),
    avatar: z
      .string()
      .regex(/^\/assets\/avatars\/pack-(?:0[1-9]|[1-9][0-9]|1[0-4][0-9]|15[01])\.png$/)
      .optional(),
  })
  .strict();
export type OfficePerson = z.infer<typeof PersonSchema>;
const PeopleSchema = z.object({ version: z.literal(1), people: z.array(PersonSchema).max(24) }).strict();
const oneTimePassword = z.string().regex(/^[A-Za-z0-9_-]{22}$/);
const invitedReceipt = z.strictObject({ id: z.string().uuid(), oneTimePassword });
const resetReceipt = z.strictObject({ oneTimePassword });
const rosterSaved = z.strictObject({ saved: z.literal(true) });
const cursorReceipt = z.strictObject({ at: z.number().finite().nonnegative() });

function browserUnavailable() {
  return Object.assign(new OwnerAuthError('Office browser authentication is unavailable', 503), { statusCode: 503 });
}

const localRead: AccountReadProof = { mixedIdentity: false, crossSite: false };

function readAccount<T>(call: () => { status: 200; data: T } | { status: 401 | 403 | 503; error: string }): T {
  let receipt: ReturnType<typeof call>;
  try {
    receipt = call();
  } catch {
    throw browserUnavailable();
  }
  if (receipt.status !== 200) throw new OwnerAuthError(receipt.error, receipt.status);
  return receipt.data;
}

export class OfficeAuthService extends OwnerAuthService {
  private people: OfficePerson[];
  private readonly accessChanging = new Set<string>();
  private readonly children = new Map<string, OwnerAuthService>();
  private readonly leases = new Map<string, { id: string; at: number }>();
  private writes: Promise<unknown> = Promise.resolve();
  private rosterRefresh: Promise<void> = Promise.resolve();
  private logins = 0;
  private readonly peopleFile: string;
  private readonly clock: () => number;
  /**
   * Set while office-people.json could not be read. The office still starts: nobody but the owner can sign in,
   * sign-in stays enforced, and nothing is written over the file until `reloadPeople` reads it.
   */
  private peopleUnreadable = false;
  private readonly peopleDeps: OwnerAuthDeps;

  constructor(
    deps: OwnerAuthDeps,
    private readonly primaryProfile: () => { name?: string; avatar?: string } = () => ({})
  ) {
    super(deps);
    this.clock = deps.now ?? Date.now;
    this.peopleFile = join(dirname(deps.store.file), 'office-people.json');
    this.peopleDeps = deps;
    this.people = [];
    try {
      this.reloadPeople();
    } catch (error) {
      console.error('[owner-auth] office-people.json could not be read; only the owner can sign in until it loads:', error);
    }
  }

  /** Read office-people.json again. Throws, changing nothing, while it cannot be read. */
  reloadPeople(): void {
    let people: OfficePerson[];
    try {
      people = PeopleSchema.parse(JSON.parse(readFileSync(this.peopleFile, 'utf8'))).people;
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== 'ENOENT') {
        this.peopleUnreadable = true;
        throw error;
      }
      people = [];
    }
    this.acceptPeople(people);
  }

  private acceptPeople(people: OfficePerson[]): void {
    const deps = this.peopleDeps;
    for (const p of people)
      if (!this.children.has(p.id))
        this.children.set(
          p.id,
          new OwnerAuthService({
            store: new OwnerAuthStore(join(dirname(deps.store.file), 'people', p.id, 'owner-auth.json')),
            auditFile: join(dirname(deps.store.file), 'people', p.id, 'owner-auth-audit.jsonl'),
            now: deps.now,
            challengeSubject: p.id,
            challengeChannel: () => this.ownerChallengeChannel(),
          })
        );
    this.people = people;
    this.peopleUnreadable = false;
  }

  private async refreshNativePeople(): Promise<void> {
    const pending = this.rosterRefresh.then(async () => {
      const text = await readFile(this.peopleFile, 'utf8');
      this.acceptPeople(PeopleSchema.parse(JSON.parse(text)).people);
    });
    this.rosterRefresh = pending.catch(() => { this.peopleUnreadable = true; });
    try {
      await pending;
    } catch {
      throw new OwnerAuthError('The Office roster was saved but its view could not be refreshed', 503);
    }
  }

  override policy() {
    return this.peopleUnreadable || this.people?.length ? ('enforce' as const) : super.policy();
  }

  private async write(change: (people: OfficePerson[]) => void): Promise<void> {
    const work = this.writes.then(async () => {
      if (this.peopleUnreadable)
        throw new OwnerAuthError('office-people.json could not be read; nothing is written over it until it loads', 503);
      const next = structuredClone(this.people);
      change(next);
      const state = PeopleSchema.parse({ version: 1, people: next });
      await writeCompanyStateFile(this.peopleFile, JSON.stringify(state));
      this.people = state.people;
    });
    this.writes = work.catch(() => {});
    await work;
  }

  override forSession(token: string | undefined): OwnerAuthService {
    if (!ownerIdentityInFront()) return this.localBrowser(token, true)?.account ?? this;
    const browser = this.nativeBrowser(token, true, 'session');
    if (!browser || browser.id === 'owner') return this;
    const account = this.children.get(browser.id);
    if (!account) throw browserUnavailable();
    return account;
  }

  override session(token: string | undefined, touch = true): OwnerSession | undefined {
    if (!ownerIdentityInFront()) return this.localBrowser(token, touch)?.session;
    const browser = this.nativeBrowser(token, touch, 'session');
    return browser && { role: browser.role, restricted: browser.restricted };
  }

  override browserAdmission(token: string | undefined, route: BrowserRouteObservation): BrowserAdmission {
    if (!ownerIdentityInFront()) return super.browserAdmission(token, route);
    const browser = this.nativeBrowser(token, true, { admission: route });
    if (!browser) return { session: undefined };
    if (browser.role === 'limited' && browser.limited === undefined) throw browserUnavailable();
    return { session: { role: browser.role, restricted: browser.restricted }, limited: browser.limited };
  }

  private localBrowser(token: string | undefined, touch: boolean) {
    const primary = super.session(token, touch);
    if (primary) return { account: this, person: undefined, session: { ...primary, role: 'owner' as const } };
    if (!token) return undefined;
    for (const person of this.people)
      if (!person.disabled && !this.accessChanging.has(person.id)) {
        const account = this.children.get(person.id);
        const session = account?.session(token, touch);
        if (account && session) return { account, person, session: { ...session, role: person.role } };
      }
    return undefined;
  }

  private nativeBrowser(token: string | undefined, touch: boolean, view: OfficeBrowserView) {
    if (!token) return undefined;
    let receipt: ReturnType<typeof dispatchOfficeBrowser>;
    try {
      receipt = dispatchOfficeBrowser(token, [...this.accessChanging], touch, view);
    } catch {
      throw browserUnavailable();
    }
    if (receipt.outcome === 'unavailable') throw browserUnavailable();
    return receipt.outcome === 'current' ? receipt : undefined;
  }

  override identity(token: string | undefined): HumanIdentity | undefined {
    if (!token) return undefined;
    if (ownerIdentityInFront()) {
      const browser = this.nativeBrowser(token, true, { identity: this.primaryProfile() });
      if (browser && !browser.person) throw browserUnavailable();
      return browser?.person;
    }
    const browser = this.localBrowser(token, true);
    if (!browser) return undefined;
    const { account, person } = browser;
    const username = account.account()!.username;
    const profile = person ?? this.primaryProfile();
    return {
      id: person?.id ?? 'owner', username, name: profile.name || username, role: browser.session.role,
      primary: !person, ...(profile.avatar ? { avatar: profile.avatar } : {}),
    };
  }

  /** In-flight access changes and the current company projection for the native identity endpoint. */
  identityObservations() {
    const { name, avatar } = this.primaryProfile();
    return { blockedScopes: [...this.accessChanging], primaryName: name, primaryAvatar: avatar };
  }

  override blockedBrowserScopes(): string[] { return [...this.accessChanging]; }

  override registrationIdentity(token: string | undefined): OwnerRegistrationIdentity {
    const person = this.identity(token),
      session = this.session(token);
    if (!person || person.role !== 'owner' || !session || session.restricted || !this.isMessageOwner(person.id))
      throw new OwnerAuthError('Current unrestricted office owner is required', 403);
    const account = this.forSession(token);
    const identity = account === this ? super.registrationIdentity(token) : account.registrationIdentity(token);
    return Object.freeze({ ...identity, personId: person.id });
  }

  override registeredResourceOwner(owner: string | undefined): OwnerRegistrationIdentity {
    // Empty canonical owner means PRIMARY, even when invited owners exist.
    if (owner === undefined) return super.registeredResourceOwner(undefined);
    let people: OfficePerson[];
    try {
      people = PeopleSchema.parse(JSON.parse(readFileSync(this.peopleFile, 'utf8'))).people;
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== 'ENOENT' || this.people.length)
        throw new OwnerAuthError('Current registered resource owner is unavailable', 403);
      people = [];
    }
    const matches: OwnerRegistrationIdentity[] = [];
    try { matches.push(super.registeredResourceOwner(owner)); } catch { /* Not this canonical account. */ }
    for (const person of people) {
      if (person.disabled || person.role !== 'owner' || this.accessChanging.has(person.id)) continue;
      const original = this.people.find(row => row.id === person.id);
      if (!original || original.disabled || original.role !== 'owner') continue;
      const child = this.children.get(person.id);
      if (!child) continue;
      try {
        matches.push(Object.freeze({ ...child.registeredResourceOwner(owner), personId: person.id }));
      } catch { /* A missing/nonmatching account supplies no candidate. */ }
    }
    if (matches.length !== 1) throw new OwnerAuthError('Current registered resource owner is unavailable', 403);
    return matches[0]!;
  }

  override inputIdentity(token: string | undefined): BrowserInputIdentity {
    const person = this.identity(token), session = this.session(token);
    if (!person || !session || session.restricted)
      throw new OwnerAuthError('Current unrestricted sign-in is required', 403);
    const account = this.forSession(token);
    const identity = account === this ? super.inputIdentity(token) : account.inputIdentity(token);
    return Object.freeze({ ...identity, scopeId: JSON.stringify([identity.scopeId, person.id]) });
  }

  override async enrollRegistrationIdentity(token: string | undefined): Promise<OwnerRegistrationIdentity> {
    const person = this.identity(token),
      session = this.session(token);
    if (!person || person.role !== 'owner' || !session || session.restricted || !this.isMessageOwner(person.id))
      throw new OwnerAuthError('Current unrestricted office owner is required', 403);
    const account = this.forSession(token);
    const enrolled =
      account === this
        ? await super.enrollRegistrationIdentity(token)
        : await account.enrollRegistrationIdentity(token);
    const current = this.registrationIdentity(token);
    if (current.personId !== person.id || current.accountId !== enrolled.accountId)
      throw new OwnerAuthError('Office account changed during enrollment', 403);
    return current;
  }

  override isMessageOwner(humanId: string | undefined): boolean {
    if (humanId === 'owner') return super.isMessageOwner(humanId);
    let people: OfficePerson[];
    try {
      people = PeopleSchema.parse(JSON.parse(readFileSync(this.peopleFile, 'utf8'))).people;
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== 'ENOENT' || this.people.length) return false;
      people = [];
    }
    // Shared-office legacy marks without an author id cannot identify a current owner.
    if (humanId === undefined) return !people.length && !this.people.length && super.isMessageOwner(humanId);
    const person = people.find(p => p.id === humanId);
    if (!person || person.role !== 'owner' || person.disabled || this.accessChanging.has(person.id)) return false;
    return this.children.get(person.id)?.isMessageOwner('owner') === true;
  }

  override async login(...args: Parameters<OwnerAuthService['login']>) {
    if (this.logins >= 2) throw new OwnerAuthError('Sign-in is busy; try again shortly', 429);
    this.logins++;
    try {
      const username = normalizeUsername(args[0]);
      const person =
        username === this.account()?.username
          ? undefined
          : this.people.find((p) => !p.disabled && this.children.get(p.id)?.account()?.username === username);
      if (person && this.accessChanging.has(person.id))
        throw new OwnerAuthError('Account access is changing; sign in again shortly', 429);
      return person ? await this.children.get(person.id)!.login(...args) : await super.login(...args);
    } finally {
      this.logins--;
    }
  }

  override async secondFactor(...args: Parameters<OwnerAuthService['secondFactor']>) {
    const subject = await this.resolveChallenge(args[0]);
    if (subject === 'owner') return super.secondFactor(...args);
    if (subject && this.accessChanging.has(subject))
      throw new OwnerAuthError('Account access is changing; sign in again shortly', 429);
    const person = this.people.find(p => p.id === subject && !p.disabled);
    if (!person) throw new OwnerAuthError('The sign-in expired; enter the password again', 401);
    return this.children.get(person.id)!.secondFactor(...args);
  }

  override async status(token: string | undefined, proof = localRead): ReturnType<OwnerAuthService['status']> {
    if (ownerIdentityInFront()) return this.nativeStatus(token, proof);
    const child = this.forSession(token);
    return child === this ? super.status(token) : child.status(token);
  }

  private nativeStatus(token: string | undefined, proof: AccountReadProof) {
    return readAccount(() => dispatchAccountStatus({
      ...proof, token, blockedScopes: [...this.accessChanging], primaryProfile: token ? this.primaryProfile() : undefined,
    }));
  }

  override async deviceList(token: string | undefined, proof = localRead): ReturnType<OwnerAuthService['deviceList']> {
    if (!ownerIdentityInFront()) return super.deviceList(token);
    return readAccount(() => dispatchAccountDevices({ ...proof, token, blockedScopes: [...this.accessChanging] }));
  }

  override setupAvailable(): boolean {
    if (!ownerIdentityInFront()) return super.setupAvailable();
    try {
      return this.nativeStatus(undefined, localRead).setupAvailable;
    } catch {
      // The durable first-claim operation stays closed while the native service is unavailable.
      return false;
    }
  }
  override track(token: string, socket: Socket): void {
    if (ownerIdentityInFront() && socket instanceof ChannelSocket) {
      this.trackNativeStream(token, socket, false);
      return;
    }
    const child = this.forSession(token);
    if (child === this) super.track(token, socket);
    else child.track(token, socket);
  }

  override trackResponse(token: string, socket: Socket, response: ServerResponse): void {
    if (!ownerIdentityInFront() || !(socket instanceof ChannelSocket)) {
      super.trackResponse(token, socket, response);
      return;
    }
    if (response.destroyed || response.writableFinished) return;
    const lease = this.trackNativeStream(token, socket, true);
    const release = () => {
      response.off('finish', release);
      response.off('close', release);
      if (!socket.destroyed) {
        try {
          releaseOfficeBrowserResponse(socket.id, lease);
        } catch {
          socket.destroy();
        }
      }
    };
    response.once('finish', release);
    response.once('close', release);
  }

  private trackNativeStream(token: string, socket: ChannelSocket, response: boolean): string {
    let receipt: ReturnType<typeof trackOfficeBrowserStream>;
    try {
      receipt = trackOfficeBrowserStream(token, socket.id, [...this.accessChanging], response);
    } catch {
      throw browserUnavailable();
    }
    if (receipt.outcome === 'tracked') return receipt.lease;
    if (receipt.outcome === 'refused')
      throw Object.assign(new OwnerAuthError('Current unrestricted owner stream authorization is required', 403), { statusCode: 403 });
    throw browserUnavailable();
  }
  override closeEnded(): number {
    let count = super.closeEnded();
    for (const child of this.children.values()) count += child.closeEnded();
    return count;
  }
  override logout(token: string | undefined, sameConsole = true): void {
    if (!token) return;
    if (ownerIdentityInFront()) {
      let receipt: ReturnType<typeof revokeOfficeBrowser>;
      try {
        receipt = revokeOfficeBrowser(token, sameConsole);
      } catch {
        throw browserUnavailable();
      }
      if (receipt.outcome === 'crossOrigin') throw new OwnerAuthError('Requests must come from this console', 403);
      for (const scope of receipt.scopes)
        if (scope === 'owner') super.closeEnded();
        else this.children.get(scope)?.closeEnded();
    } else {
      const child = this.forSession(token);
      if (child === this) super.logout(token);
      else child.logout(token);
    }
    this.leases.delete(sha256(token));
  }

  usernameAvailable(username: string, token?: string): boolean {
    const own = this.identity(token)?.id,
      normalized = normalizeUsername(username);
    if (own !== 'owner' && normalized === this.account()?.username) return false;
    return !this.people.some((p) => p.id !== own && this.children.get(p.id)?.account()?.username === normalized);
  }

  async create(
    input: { username: string; name: string; role: 'owner' | 'limited'; rooms: string[] },
    actor = 'office-owner',
    proof?: OwnerMutationProof,
  ) {
    const native = this.nativeAccountCommands();
    if (native) {
      const { username, ...profile } = input;
      const result = await sendRosterChange(native, proof, 'invitePerson', {
        input: { username, profile }, sharedOffice: !isMultiUserMode(),
      }, invitedReceipt);
      return { person: await this.acceptNativePerson(result.id), oneTimePassword: result.oneTimePassword };
    }
    if (isMultiUserMode())
      throw new OwnerAuthError('Shared-office accounts are unavailable in separate-workspace mode', 409);
    if (this.policy() !== 'enforce')
      throw new OwnerAuthError('Enable enforced owner sign-in before adding people', 409);
    if (this.people.length >= 24) throw new OwnerAuthError('This office has reached its human-account limit', 409);
    const person = PersonSchema.parse({ name: input.name, role: input.role, rooms: input.rooms, id: randomUUID() });
    if (!this.usernameAvailable(input.username)) throw new OwnerAuthError('That login username is already in use', 409);
    const child = new OwnerAuthService({
      store: new OwnerAuthStore(join(dirname(this.peopleFile), 'people', person.id, 'owner-auth.json')),
      auditFile: join(dirname(this.peopleFile), 'people', person.id, 'owner-auth-audit.jsonl'),
      now: this.clock,
      challengeSubject: person.id,
      challengeChannel: () => this.ownerChallengeChannel(),
    });
    const result = await bootstrap(child.store, input.username, {
      enforce: true,
      now: this.clock(),
      auditActor: actor,
    });
    this.children.set(person.id, child);
    try {
      await this.write((people) => {
        if (!this.usernameAvailable(input.username))
          throw new OwnerAuthError('That login username is already in use', 409);
        people.push(person);
      });
    } catch (error) {
      this.children.delete(person.id);
      throw error;
    }
    return { person: this.publicPerson(person), oneTimePassword: result.oneTimePassword };
  }

  async update(
    id: string,
    patch: Partial<Pick<OfficePerson, 'name' | 'role' | 'rooms' | 'disabled'>> & { avatar?: string | null },
    proof?: OwnerMutationProof,
    ownProfile = false,
  ) {
    const native = this.nativeAccountCommands();
    if (native) {
      await sendRosterChange(native, proof, 'editPerson', { scope: id, patch, ownProfile }, rosterSaved);
      if (patch.role !== undefined || patch.rooms !== undefined || patch.disabled !== undefined) this.clearPresence(id);
      return this.acceptNativePerson(id);
    }
    if (!this.people.some((p) => p.id === id)) throw new OwnerAuthError('No such person', 404);
    const accessChange = patch.role !== undefined || patch.rooms !== undefined || patch.disabled !== undefined;
    if (this.accessChanging.has(id)) throw new OwnerAuthError('Account access is already changing', 409);
    if (accessChange) this.changeBrowserAccess(id, true);
    try {
      if (accessChange) {
        // Revoke before publishing the new authority; the gate also blocks in-flight re-login.
        await this.children.get(id)!.logoutEverywhere();
        this.clearPresence(id);
      }
      await this.write((people) => {
        const index = people.findIndex((p) => p.id === id);
        const next = { ...people[index], ...patch };
        if (next.avatar === null) delete next.avatar;
        people[index] = PersonSchema.parse(next);
      });
      return this.publicPerson(this.people.find((p) => p.id === id)!);
    } finally {
      if (accessChange) this.changeBrowserAccess(id, false);
    }
  }

  private changeBrowserAccess(id: string, active: boolean): void {
    try {
      if (ownerIdentityInFront()) changeOfficeBrowserAccess(id, active);
    } catch {
      throw browserUnavailable();
    }
    if (active) this.accessChanging.add(id);
    else this.accessChanging.delete(id);
  }

  async reset(id: string, actor = 'office-owner', proof?: OwnerMutationProof) {
    const native = this.nativeAccountCommands();
    if (native) {
      const result = await sendRosterChange(native, proof, 'resetPerson', id, resetReceipt);
      this.clearPresence(id);
      return result;
    }
    const child = this.children.get(id);
    if (!child) throw new OwnerAuthError('No such person', 404);
    const result = await resetPassword(child.store, this.clock(), actor);
    child.invalidateSessions();
    this.clearPresence(id);
    return { oneTimePassword: result };
  }
  private clearPresence(id: string): void {
    for (const [key, lease] of this.leases) if (lease.id === id) this.leases.delete(key);
  }
  private async acceptNativePerson(id: string) {
    await this.refreshNativePeople();
    const person = this.people.find((entry) => entry.id === id);
    if (!person) throw browserUnavailable();
    return this.publicPerson(person);
  }
  private publicPerson(p: OfficePerson) {
    const { readAt: _readAt, ...publicFields } = p;
    return { ...publicFields, username: this.children.get(p.id)?.account()?.username ?? '' };
  }
  list() {
    return this.people.map((p) => this.publicPerson(p));
  }
  cursor(id: string, roomId: string): number | undefined {
    return id === 'owner' ? undefined : (this.people.find((p) => p.id === id)?.readAt[roomId] ?? 0);
  }
  async markRead(id: string, roomId: string, at?: number, proof?: OwnerMutationProof): Promise<number> {
    const native = this.nativeAccountCommands();
    if (native) {
      const result = await sendRosterChange(native, proof, 'advanceRosterCursor', { roomId, at }, cursorReceipt);
      await this.refreshNativePeople();
      return result.at;
    }
    const now = this.clock();
    await this.write((people) => {
      const person = people.find((p) => p.id === id);
      if (!person) throw new OwnerAuthError('No such person', 404);
      if (!Object.hasOwn(person.readAt, roomId) && Object.keys(person.readAt).length >= 250)
        delete person.readAt[Object.entries(person.readAt).sort((a, b) => a[1] - b[1])[0][0]];
      person.readAt[roomId] = Math.max(person.readAt[roomId] || 0, Math.min(at ?? now, now));
    });
    return this.cursor(id, roomId)!;
  }
  canRead(person: HumanIdentity, room: { id: string; kind?: string; archivedAt?: number; owner?: string }): boolean {
    if (room.kind === 'dm' || room.archivedAt || room.owner !== undefined) return false;
    return (
      person.role === 'owner' ||
      !!this.people.find((p) => p.id === person.id && !p.disabled && p.rooms.includes(room.id))
    );
  }
  heartbeat(token: string): void {
    const person = this.identity(token);
    if (!person || this.session(token)?.restricted) return;
    this.prunePresence();
    if (this.leases.size < 1024 || this.leases.has(sha256(token)))
      this.leases.set(sha256(token), { id: person.id, at: this.clock() });
  }
  private prunePresence() {
    for (const [key, lease] of this.leases) if (this.clock() - lease.at > 65_000) this.leases.delete(key);
  }
  members(room: { id: string; kind?: string; archivedAt?: number; owner?: string }) {
    this.prunePresence();
    const primary = this.account(),
      profile = this.primaryProfile();
    const people: HumanIdentity[] = primary
      ? [
          {
            id: 'owner',
            username: primary.username,
            name: profile.name || primary.username,
            role: 'owner',
            primary: true,
            ...(profile.avatar ? { avatar: profile.avatar } : {}),
          },
        ]
      : [];
    for (const p of this.people)
      if (!p.disabled)
        people.push({
          id: p.id,
          username: this.children.get(p.id)?.account()?.username || '',
          name: p.name,
          role: p.role,
          primary: false,
          ...(p.avatar ? { avatar: p.avatar } : {}),
        });
    return people
      .filter((p) => this.canRead(p, room))
      .map((p) => ({
        id: p.id,
        name: p.name,
        role: p.role,
        avatar: p.avatar,
        online: [...this.leases.values()].some((l) => l.id === p.id),
      }));
  }
}
