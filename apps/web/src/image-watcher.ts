/** Forward filesystem observations to the native session artifact owner. */
import { EventEmitter } from 'node:events';
import { watch, type FSWatcher } from 'chokidar';
import { nativeOffice, type NativeSessionArtifacts } from './owner-auth/native-module.js';
import { UPLOAD_DIR_NAMES } from './web/paste-image-gc.js';

interface SessionWatch {
  workingDir: string;
  files: FSWatcher;
  artifacts: NativeSessionArtifacts;
}

export class ImageWatcher extends EventEmitter {
  private readonly watches = new Map<string, SessionWatch>();
  private running = false;

  constructor() {
    super();
    this.setMaxListeners(50);
  }

  isRunning(): boolean {
    return this.running;
  }

  start(): void {
    this.running = true;
  }

  stop(): void {
    this.running = false;
    for (const sessionId of this.watches.keys()) this.unwatchSession(sessionId);
  }

  watchSession(sessionId: string, workingDir: string): void {
    this.start();
    if (this.watches.get(sessionId)?.workingDir === workingDir) return;
    this.unwatchSession(sessionId);

    try {
      const artifacts = new (nativeOffice().OfficeSessionArtifacts)(sessionId, workingDir, UPLOAD_DIR_NAMES);
      const files = watch(workingDir, {
        ignoreInitial: true,
        awaitWriteFinish: { stabilityThreshold: 500, pollInterval: 100 },
        ignored: (path: string) => artifacts.ignores(path),
      });
      files.on('add', (path: string) => {
        const deadline = artifacts.schedule(path);
        if (deadline) {
          deadline.listen(() => this.publish(sessionId, artifacts, path, deadline.id));
        }
      });
      files.on('error', (error: Error) => this.emit('image:error', error, sessionId));
      this.watches.set(sessionId, { workingDir, files, artifacts });
    } catch (error) {
      this.report(error, sessionId);
    }
  }

  unwatchSession(sessionId: string): void {
    const entry = this.watches.get(sessionId);
    if (!entry) return;
    this.watches.delete(sessionId);
    entry.artifacts.close();
    try {
      void entry.files.close().catch((error: unknown) => this.report(error, sessionId));
    } catch (error) {
      this.report(error, sessionId);
    }
  }

  getWatchedSessions(): string[] {
    return [...this.watches.keys()];
  }

  private publish(sessionId: string, artifacts: NativeSessionArtifacts, path: string, generation: number): void {
    try {
      const discovery = artifacts.finish(path, generation, Date.now());
      if (!discovery) return;
      const { attachmentType, extension, ...event } = discovery;
      if (attachmentType && extension) {
        this.emit('attachment:detected', { ...event, attachmentType, extension });
      } else {
        this.emit('image:detected', event);
      }
    } catch (error) {
      this.report(error, sessionId);
    }
  }

  private report(error: unknown, sessionId: string): void {
    this.emit('image:error', error instanceof Error ? error : new Error(String(error)), sessionId);
  }
}

export const imageWatcher = new ImageWatcher();
