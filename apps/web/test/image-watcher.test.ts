import { EventEmitter } from 'node:events';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { watch } from 'chokidar';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ImageWatcher } from '../src/image-watcher.js';

class Observer extends EventEmitter {
  close = vi.fn(async () => {});
}

vi.mock('chokidar', () => ({
  watch: vi.fn(() => new Observer()),
}));

function observer(index = 0): Observer {
  return vi.mocked(watch).mock.results[index]!.value as unknown as Observer;
}

describe('ImageWatcher', () => {
  let watcher: ImageWatcher;
  let root: string;

  beforeEach(() => {
    vi.mocked(watch).mockClear();
    watcher = new ImageWatcher();
    root = mkdtempSync(join(tmpdir(), 'reverie-artifacts-'));
  });

  afterEach(() => {
    watcher.stop();
    rmSync(root, { recursive: true, force: true });
  });

  function add(name: string, index = 0): string {
    const file = join(root, name);
    writeFileSync(file, 'file');
    observer(index).emit('add', file);
    return file;
  }

  it('keeps a single observer per session and closes it when replacing its directory', () => {
    expect(watcher.isRunning()).toBe(false);
    watcher.start();
    watcher.start();
    watcher.watchSession('one', root);
    watcher.watchSession('one', root);
    expect(watcher.isRunning()).toBe(true);
    expect(watch).toHaveBeenCalledTimes(1);
    watcher.watchSession('one', join(root, 'other'));
    expect(watch).toHaveBeenCalledTimes(2);
    expect(observer().close).toHaveBeenCalledTimes(1);
    expect(watcher.getWatchedSessions()).toEqual(['one']);
    watcher.unwatchSession('unknown');
    watcher.stop();
    expect(observer(1).close).toHaveBeenCalledTimes(1);
    expect(watcher.isRunning()).toBe(false);
    expect(watcher.getWatchedSessions()).toEqual([]);
  });

  it('keeps stability checks and skips the Office upload directories', () => {
    watcher.watchSession('one', root);
    const options = vi.mocked(watch).mock.calls[0]![1]!;
    expect(options).toMatchObject({
      ignoreInitial: true, awaitWriteFinish: { stabilityThreshold: 500, pollInterval: 100 },
    });
    const ignored = options.ignored as (path: string) => boolean;
    expect(ignored(join(root, '.reverie-uploads', 'note.pdf'))).toBe(true);
    expect(ignored(join(root, '.claude-images', 'note.png'))).toBe(true);
    expect(ignored(join(root, '.git', 'note.png'))).toBe(true);
    expect(ignored(join(root, 'docs', 'report.pdf'))).toBe(false);
  });

  it('publishes image and attachment metadata from the native owner', async () => {
    const image = vi.fn();
    const attachment = vi.fn();
    watcher.on('image:detected', image);
    watcher.on('attachment:detected', attachment);
    watcher.watchSession('one', root);
    const photo = add('photo.JPEG');
    const report = add('report.PDF');
    add('skipped.txt');
    await vi.waitFor(() => expect(attachment).toHaveBeenCalledTimes(1), { timeout: 2500 });
    expect(image).toHaveBeenCalledExactlyOnceWith({
      sessionId: 'one', filePath: photo, fileName: 'photo.JPEG', relativePath: 'photo.JPEG',
      timestamp: expect.any(Number), size: 4,
    });
    expect(attachment).toHaveBeenCalledExactlyOnceWith({
      sessionId: 'one', filePath: report, fileName: 'report.PDF', relativePath: 'report.PDF',
      timestamp: expect.any(Number), size: 4, extension: 'pdf', attachmentType: 'pdf',
    });
  });

  it('debounces each file within its own session and cancels the unwatched scope', async () => {
    const image = vi.fn();
    watcher.on('image:detected', image);
    watcher.watchSession('one', root);
    watcher.watchSession('two', root);
    const file = add('photo.jpg');
    observer().emit('add', file);
    observer(1).emit('add', file);
    watcher.unwatchSession('one');
    observer().emit('add', file);
    await vi.waitFor(() => expect(image).toHaveBeenCalledTimes(1), { timeout: 2500 });
    expect(image).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ sessionId: 'two' }));
    await sleep(250);
    expect(image).toHaveBeenCalledTimes(1);
  });

  it('limits a simultaneous burst to twenty events and reports path errors', async () => {
    const image = vi.fn();
    const error = vi.fn();
    watcher.on('image:detected', image);
    watcher.on('image:error', error);
    watcher.watchSession('one', root);
    observer().emit('add', join(root, 'missing.jpg'));
    await vi.waitFor(() => expect(error).toHaveBeenCalledExactlyOnceWith(expect.any(Error), 'one'));
    for (let i = 0; i < 25; i++) add(`photo-${i}.jpg`);
    await vi.waitFor(() => expect(image).toHaveBeenCalledTimes(20), { timeout: 2500 });
    await sleep(250);
    expect(image).toHaveBeenCalledTimes(20);
  });
});
