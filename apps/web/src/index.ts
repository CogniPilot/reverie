#!/usr/bin/env node
/**
 * @fileoverview Reverie CLI entry point
 *
 * This is the main executable entry point for the Reverie CLI.
 * It sets up global error handlers and invokes the CLI parser.
 *
 * @module index
 */

import './config/reverie-env.js';
import { program } from './cli.js';

// Detect if we're running the web server (long-lived process)
// In web mode, we should NOT exit on transient errors — log and continue
const isWebMode = process.argv.includes('web');

// COD-115: Reverie IS a tmux controller; it must never present as a tmux *client*.
// If the web server is launched from inside a tmux pane it inherits TMUX/TMUX_PANE,
// and tmux's nesting guard then kills every new attach-bridge PTY (exit 1 → respawn
// loop, crash-looping any new tmux-backed session). Scrub at the root so every
// downstream `{...process.env}` spread (attach, send-keys, create) is clean regardless
// of launch context. `delete` (not `= undefined`, which node-pty serializes as the
// literal string "undefined" and fails to clear).
if (isWebMode) {
  delete process.env.TMUX;
  delete process.env.TMUX_PANE;
}

import { dataPath } from './config/instance.js';
import { ProcessFaultBudget, recordFaultExit } from './process-fault-budget.js';

// In web mode an uncaught error is logged and the server keeps running. It ends only when one source of error
// repeats at a rate that shows the process itself is broken (process-fault-budget.ts), after recording why.
const faults = new ProcessFaultBudget();

function trackError(error: unknown): void {
  const now = Date.now();
  const verdict = faults.note(error, now);
  if (!verdict.exit) return;
  const record = dataPath('process-fault-exit.json');
  console.error(`[FATAL] ${verdict.reason}; exiting so that a fresh process is started (recorded in ${record})`);
  recordFaultExit(record, verdict, error, now);
  process.exit(1);
}

// Handle uncaught errors
process.on('uncaughtException', (err) => {
  console.error('Uncaught exception:', err.message);
  if (isWebMode) {
    console.error('[RECOVERED] Server continuing after uncaught exception:', err.stack);
    trackError(err);
  } else {
    process.exit(1);
  }
});

process.on('unhandledRejection', (reason) => {
  console.error('Unhandled rejection:', reason);
  if (isWebMode) {
    console.error('[RECOVERED] Server continuing after unhandled rejection');
    trackError(reason);
  } else {
    process.exit(1);
  }
});

// Run CLI
program.parse();
