/**
 * @fileoverview Tests for CLI environment builders.
 *
 * Port: N/A (no server needed)
 */

import { describe, it, expect } from 'vitest';
import { directClaudeEnvironment, muxAttachEnvironment, directShellEnvironment } from '../src/config/cli-registry/startup.js';

describe('session locale', () => {
  it('uses the built-in UTF-8 locale across direct and mux attach processes', () => {
    for (const env of [directClaudeEnvironment('test-session'), directShellEnvironment('test-session'), muxAttachEnvironment()]) {
      expect(env.LANG).toBe('C.UTF-8');
      expect(env.LC_ALL).toBe('C.UTF-8');
    }
  });
});

describe('muxAttachEnvironment', () => {
  it('does not pass an inherited tmux context into tmux attach clients', () => {
    const originalTmux = process.env.TMUX;
    const originalTmuxPane = process.env.TMUX_PANE;
    process.env.TMUX = '/tmp/tmux-1000/reverie,1169416,9';
    process.env.TMUX_PANE = '%9';

    try {
      const env = muxAttachEnvironment();

      expect(env.TMUX).toBeUndefined();
      expect(env.TMUX_PANE).toBeUndefined();
    } finally {
      if (originalTmux === undefined) {
        delete process.env.TMUX;
      } else {
        process.env.TMUX = originalTmux;
      }
      if (originalTmuxPane === undefined) {
        delete process.env.TMUX_PANE;
      } else {
        process.env.TMUX_PANE = originalTmuxPane;
      }
    }
  });

  // COD-115: `{...process.env, TMUX: undefined}` leaves the KEY present with value
  // undefined; node-pty serializes that as the literal string "TMUX=undefined", which
  // still trips tmux's nesting guard and kills the attach-bridge PTY (exit 1 → respawn
  // loop). The keys must be genuinely ABSENT, which only `delete` achieves.
  it('deletes tmux/claude context keys entirely (absent, not present-with-undefined) (COD-115)', () => {
    const saved = {
      TMUX: process.env.TMUX,
      TMUX_PANE: process.env.TMUX_PANE,
      CLAUDECODE: process.env.CLAUDECODE,
    };
    process.env.TMUX = '/tmp/tmux-1000/reverie,1169416,9';
    process.env.TMUX_PANE = '%9';
    process.env.CLAUDECODE = '1';

    try {
      const env = muxAttachEnvironment();

      expect('TMUX' in env).toBe(false);
      expect('TMUX_PANE' in env).toBe(false);
      expect('CLAUDECODE' in env).toBe(false);
    } finally {
      for (const [k, v] of Object.entries(saved)) {
        if (v === undefined) {
          delete process.env[k];
        } else {
          process.env[k] = v;
        }
      }
    }
  });
});

describe('spawn env REVERIE_API_URL (no fallback)', () => {
  const withApiUrl = (value: string | undefined, fn: () => void) => {
    const original = process.env.REVERIE_API_URL;
    if (value === undefined) delete process.env.REVERIE_API_URL;
    else process.env.REVERIE_API_URL = value;
    try {
      fn();
    } finally {
      if (original === undefined) delete process.env.REVERIE_API_URL;
      else process.env.REVERIE_API_URL = original;
    }
  };

  it('passes the server-stamped URL through verbatim', async () => {
    const { directClaudeEnvironment, directShellEnvironment } = await import('../src/config/cli-registry/startup.js');
    withApiUrl('https://127.0.0.1:3199', () => {
      expect(directClaudeEnvironment('test-session').REVERIE_API_URL).toBe('https://127.0.0.1:3199');
      expect(directShellEnvironment('test-session').REVERIE_API_URL).toBe('https://127.0.0.1:3199');
    });
  });

  // A hardcoded fallback was the wrong scheme on HTTPS installs. The key must be
  // genuinely ABSENT when unset: present-with-undefined would serialize through
  // node-pty as the literal string "REVERIE_API_URL=undefined" (COD-115).
  it('leaves the key absent (not undefined, not a fallback) when the server has not stamped one', async () => {
    const { directClaudeEnvironment, directShellEnvironment } = await import('../src/config/cli-registry/startup.js');
    withApiUrl(undefined, () => {
      for (const env of [directClaudeEnvironment('test-session'), directShellEnvironment('test-session')]) {
        expect('REVERIE_API_URL' in env).toBe(false);
        expect(JSON.stringify(env)).not.toContain('localhost:3000');
      }
    });
  });
});
