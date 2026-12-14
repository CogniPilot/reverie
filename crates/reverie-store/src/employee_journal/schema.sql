CREATE TABLE IF NOT EXISTS journal_entries (
  id INTEGER PRIMARY KEY, owner TEXT NOT NULL, employee_id TEXT NOT NULL, room_id TEXT NOT NULL,
  turn_id TEXT NOT NULL, committed_ms INTEGER NOT NULL, payload_hash TEXT NOT NULL, payload TEXT NOT NULL,
  UNIQUE(owner, employee_id, turn_id));
CREATE INDEX IF NOT EXISTS journal_entries_employee ON journal_entries(owner, employee_id, id);
CREATE VIRTUAL TABLE IF NOT EXISTS journal_fts USING fts5(text, tokenize = 'porter unicode61');
CREATE VIRTUAL TABLE IF NOT EXISTS journal_project_fts USING fts5(text, tokenize = 'porter unicode61');
CREATE TABLE IF NOT EXISTS journal_links (
  entry_id INTEGER NOT NULL, target_id INTEGER NOT NULL, kind TEXT NOT NULL CHECK (kind IN ('supersedes', 'related')),
  PRIMARY KEY(entry_id, target_id, kind));
CREATE INDEX IF NOT EXISTS journal_links_target ON journal_links(target_id, kind);
CREATE TABLE IF NOT EXISTS journal_attempts (
  id INTEGER PRIMARY KEY, owner TEXT NOT NULL, employee_id TEXT NOT NULL, turn_id TEXT NOT NULL,
  at_ms INTEGER NOT NULL, outcome TEXT NOT NULL, gates TEXT NOT NULL, entry_id INTEGER);
CREATE INDEX IF NOT EXISTS journal_attempts_employee ON journal_attempts(owner, employee_id, at_ms);
CREATE INDEX IF NOT EXISTS journal_attempts_turn ON journal_attempts(owner, employee_id, turn_id, id);
CREATE TABLE IF NOT EXISTS journal_imports (
  owner TEXT NOT NULL, scope TEXT NOT NULL, legacy_table TEXT NOT NULL, legacy_id INTEGER NOT NULL, legacy_ms INTEGER NOT NULL,
  employee_id TEXT NOT NULL, entry_id INTEGER NOT NULL, at_ms INTEGER NOT NULL, bulk INTEGER NOT NULL,
  PRIMARY KEY(owner, scope, legacy_table, legacy_id, legacy_ms));
CREATE INDEX IF NOT EXISTS journal_imports_employee ON journal_imports(owner, employee_id, at_ms);
CREATE TABLE IF NOT EXISTS journal_outcomes (
  entry_id INTEGER PRIMARY KEY, target_id INTEGER NOT NULL, status TEXT NOT NULL CHECK (status IN ('done', 'dropped', 'result')));
CREATE INDEX IF NOT EXISTS journal_outcomes_target ON journal_outcomes(target_id, entry_id);
