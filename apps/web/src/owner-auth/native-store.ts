import { execFile, type ChildProcess } from 'node:child_process';
import type { OwnerPolicy } from './store.js';

const OUTPUT_LIMIT = 2 * 1024 * 1024;

export type OwnerAccountAction = 'edit' | 'claim' | 'repair-marker';
type Outcome = { code: number | string | null; stdout: string };

export function ownerNativeBinary(): string {
  return process.env.REVERIE_OWNER_STORE_BIN || 'reverie-backend';
}

/** The native process owns the original flock through the read, update and durable reply. */
export class OwnerAccountTransaction {
  private readonly child: ChildProcess;
  private readonly exited: Promise<Outcome>;

  constructor(path: string, waitSeconds: number, action: OwnerAccountAction, marker?: OwnerPolicy) {
    const args = ['--owner-account', action, path, String(Math.round(waitSeconds * 1000))];
    if (marker) args.push(marker);
    let finish!: (value: Outcome) => void;
    this.exited = new Promise(resolve => { finish = resolve; });
    this.child = execFile(ownerNativeBinary(), args, {
      env: { PATH: process.env.PATH }, timeout: Math.ceil(waitSeconds * 1000) + 5000, maxBuffer: OUTPUT_LIMIT,
    }, (error, stdout) => finish({ code: error ? error.code ?? null : 0, stdout }));
    // Final failure comes from the process result, including a refusal before it reads stdin.
    this.child.stdin?.on('error', () => {});
  }

  private static failure(outcome: Outcome): Error {
    return new Error(outcome.code === 75
      ? 'The owner account is busy; nothing was written. Try again.'
      : 'The native owner account transaction did not confirm publication');
  }

  async snapshot(): Promise<string | null> {
    const stdout = this.child.stdout;
    if (!stdout) throw new Error('Native owner account output unavailable');
    let line = '';
    let receive: ((chunk: string) => void) | undefined;
    const frame = new Promise<string>((resolve, reject) => {
      receive = chunk => {
        line += chunk;
        const end = line.indexOf('\n');
        if (end >= 0) resolve(line.slice(0, end));
        else if (line.length > OUTPUT_LIMIT) reject(new Error('Invalid owner account snapshot'));
      };
      stdout.on('data', receive);
    });
    try {
      const response = await Promise.race([frame, this.exited.then(outcome => { throw OwnerAccountTransaction.failure(outcome); })]);
      let parsed: { snapshot?: unknown };
      try { parsed = JSON.parse(response); }
      catch { throw new Error('Invalid owner account snapshot'); }
      if (parsed?.snapshot === null) return null;
      if (typeof parsed?.snapshot !== 'string') throw new Error('Invalid owner account snapshot');
      return Buffer.from(parsed.snapshot, 'base64').toString('utf8');
    } finally {
      if (receive) stdout.off('data', receive);
    }
  }

  async submit(update?: string): Promise<boolean> {
    this.child.stdin?.end(update);
    const outcome = await this.exited;
    if (outcome.code !== 0) throw OwnerAccountTransaction.failure(outcome);
    const result = outcome.stdout.trimEnd().split('\n').at(-1);
    if (result === 'committed') return true;
    if (result === 'skipped') return false;
    throw OwnerAccountTransaction.failure(outcome);
  }

  async close(): Promise<void> {
    if (this.child.stdin?.writable) this.child.stdin.end();
    await this.exited;
  }
}
