import { describe, it, expect } from 'vitest';
import fs from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { nativeOffice } from '../src/owner-auth/native-module.js';
import { dockerWorkerClientFollowersPath } from '../src/docker-employee-runtime.js';
import { WorkerClientFollowers } from '../src/worker-client-followers.js';
function fixture() {
  return fs.mkdtempSync(join(tmpdir(), 'docker-key-'));
}
describe('private container-owned callback key', () => {
  it('stays current when the office records the laptop clients that follow its own', () => {
    const dir = fixture(),
      key = nativeOffice().OfficeWorkerKey.open(dir),
      file = dockerWorkerClientFollowersPath(dir);
    expect(file.startsWith(dir + '/')).toBe(false);
    // The first ask of a laptop client writes the record; a write inside the key directory revoked the runtime.
    const followers = WorkerClientFollowers.open(file, 'a'.repeat(64));
    followers.follows('b'.repeat(64));
    expect(fs.existsSync(file)).toBe(true);
    expect(key.current()).toBe(true);
    key.close();
    fs.rmSync(dir, { recursive: true });
    fs.rmSync(file, { force: true });
  });
  it('initializes once and reopens the exact persisted key', () => {
    const dir = fixture(),
      first = nativeOffice().OfficeWorkerKey.open(dir),
      id = first.instanceId,
      bytes = first.recoveryKey().key;
    expect(first.current()).toBe(true);
    first.close();
    const second = nativeOffice().OfficeWorkerKey.open(dir);
    expect(second.instanceId).toBe(id);
    expect(second.recoveryKey().key).toBe(bytes);
    second.close();
    fs.rmSync(dir, { recursive: true });
  });
  it('rejects an existing public directory without chmod repair', () => {
    const dir = fixture();
    fs.chmodSync(dir, 0o755);
    expect(() => nativeOffice().OfficeWorkerKey.open(dir)).toThrow();
    expect(fs.statSync(dir).mode & 0o777).toBe(0o755);
    fs.rmSync(dir, { recursive: true });
  });
  it('retains original FD and revokes on same-byte pathname replacement', () => {
    const dir = fixture(),
      key = nativeOffice().OfficeWorkerKey.open(dir),
      path = join(dir, 'worker-identity.json'),
      body = fs.readFileSync(path);
    fs.renameSync(path, path + '.original');
    fs.writeFileSync(path, body, { mode: 0o600 });
    expect(key.current()).toBe(false);
    key.close();
    fs.rmSync(dir, { recursive: true });
  });
  it('revocation is sticky even when original inode is restored', () => {
    const dir = fixture(),
      key = nativeOffice().OfficeWorkerKey.open(dir),
      path = join(dir, 'worker-identity.json');
    fs.renameSync(path, path + '.original');
    expect(key.current()).toBe(false);
    fs.renameSync(path + '.original', path);
    expect(key.current()).toBe(false);
    key.close();
    fs.rmSync(dir, { recursive: true });
  });
  it('rejects symlink keys without following their target', () => {
    const dir = fixture();
    fs.writeFileSync(join(dir, 'target'), 'private', { mode: 0o600 });
    fs.symlinkSync(join(dir, 'target'), join(dir, 'worker-identity.json'));
    expect(() => nativeOffice().OfficeWorkerKey.open(dir)).toThrow();
    expect(fs.readFileSync(join(dir, 'target'), 'utf8')).toBe('private');
    fs.rmSync(dir, { recursive: true });
  });
  it('rejects nested duplicate or noncanonical private key records', () => {
    const dir = fixture();
    fs.writeFileSync(join(dir, 'worker-identity.json'), '{"version":1,"version":1}', { mode: 0o600 });
    expect(() => nativeOffice().OfficeWorkerKey.open(dir)).toThrow();
    fs.rmSync(dir, { recursive: true });
  });
});

describe('consuming original key closure', () => {
  it('a second successful cleanup never closes a descriptor reused by another owner', () => {
    const dir = fixture(),
      key = nativeOffice().OfficeWorkerKey.open(dir);
    key.close();
    const other = fs.openSync(join(dir, 'unrelated'), 'w', 0o600);
    key.close();
    expect(fs.fstatSync(other).isFile()).toBe(true);
    fs.closeSync(other);
    fs.rmSync(dir, { recursive: true });
  });
});
describe('what a new office process would read, for the office’s own restart', () => {
  it('says the same identity is on disk after a change that revoked the key but left its bytes alone', () => {
    const dir = fixture(),
      key = nativeOffice().OfficeWorkerKey.open(dir),
      stamp = key.stamp();
    expect(key.sameOnDisk()).toBe(true);
    // A file made beside the key changes the directory, which revokes the key for good.
    fs.writeFileSync(join(dir, 'stray'), '');
    expect(key.current()).toBe(false);
    expect(key.stamp()).not.toBe(stamp);
    expect(key.sameOnDisk()).toBe(true);
    // Reading changes nothing, and does not make the key current again.
    expect(key.stamp()).toBe(key.stamp());
    expect(key.current()).toBe(false);
    const again = nativeOffice().OfficeWorkerKey.open(dir);
    expect(again.instanceId).toBe(key.instanceId);
    again.close();
    key.close();
    fs.rmSync(dir, { recursive: true });
  });
  it('says no when another key, no key or a public key is on disk, and creates nothing', () => {
    const dir = fixture(),
      key = nativeOffice().OfficeWorkerKey.open(dir),
      path = join(dir, 'worker-identity.json'),
      body = fs.readFileSync(path, 'utf8');
    const other = JSON.parse(body) as { key: string };
    other.key = other.key.startsWith('0') ? '1' + other.key.slice(1) : '0' + other.key.slice(1);
    fs.writeFileSync(path, JSON.stringify(other));
    expect(key.sameOnDisk()).toBe(false);
    fs.writeFileSync(path, body);
    expect(key.sameOnDisk()).toBe(true);
    fs.chmodSync(path, 0o644);
    expect(key.sameOnDisk()).toBe(false);
    fs.chmodSync(path, 0o600);
    fs.chmodSync(dir, 0o755);
    expect(key.sameOnDisk()).toBe(false);
    fs.chmodSync(dir, 0o700);
    fs.rmSync(path);
    expect(key.sameOnDisk()).toBe(false);
    expect(fs.existsSync(path)).toBe(false);
    expect(key.stamp()).toMatch(/\|unreadable$/);
    key.close();
    fs.rmSync(dir, { recursive: true });
  });
});
