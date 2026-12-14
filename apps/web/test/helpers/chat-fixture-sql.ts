import { execFileSync } from 'node:child_process';

// Use a separate process when a fixture needs direct SQLite access. The live
// store and Node's bundled SQLite have separate in-process file lock registries.
const FIXTURE_QUERY = `
const { readFileSync } = require('node:fs');
const { DatabaseSync } = require('node:sqlite');
const input = JSON.parse(readFileSync(0, 'utf8'));
const db = new DatabaseSync(input.file);
try {
  db.exec('PRAGMA busy_timeout = 3000');
  if (input.rows) console.log(JSON.stringify(db.prepare(input.sql).all(...input.parameters)));
  else if (input.parameters.length) db.prepare(input.sql).run(...input.parameters);
  else db.exec(input.sql);
} finally {
  db.close();
}`;

export function chatFixtureSql(file: string, sql: string, options: { rows?: boolean; parameters?: unknown[] } = {}):
  Array<Record<string, unknown>> {
  const stdout = execFileSync(process.execPath, ['--disable-warning=ExperimentalWarning', '-e', FIXTURE_QUERY], {
    encoding: 'utf8',
    timeout: 5000,
    input: JSON.stringify({ file, sql, rows: options.rows, parameters: options.parameters ?? [] }),
  });
  return options.rows ? JSON.parse(stdout) as Array<Record<string, unknown>> : [];
}
