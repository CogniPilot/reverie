import { createRequire } from 'node:module';

// node:sqlite has no types in this @types/node; only what is used here.
interface SqlStatement {
  run(...params: unknown[]): { changes: number | bigint; lastInsertRowid: number | bigint };
  get(...params: unknown[]): Record<string, unknown> | undefined;
  all(...params: unknown[]): Array<Record<string, unknown>>;
  iterate(...params: unknown[]): IterableIterator<Record<string, unknown>>;
}
export interface SqlDatabase {
  exec(sql: string): void;
  prepare(sql: string): SqlStatement;
  close(): void;
}
interface SqliteModule {
  DatabaseSync: new (path: string, options?: { readOnly?: boolean }) => SqlDatabase;
}

let sqliteModule: SqliteModule | undefined;
export function sqlite(): SqliteModule {
  return (sqliteModule ??= createRequire(import.meta.url)('node:sqlite') as SqliteModule);
}
