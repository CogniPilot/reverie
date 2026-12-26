import { describe, it, expect } from 'vitest';
import { muxStartupProgram } from '../src/config/cli-registry/startup.js';

const nofile = 'ulimit -Sn 2147483646 2>/dev/null || ulimit -n 2147483646 2>/dev/null || true';

describe('mux startup priority', () => {
  it('keeps the command as-is when priority adjustment is disabled', () => {
    expect(muxStartupProgram('claude', { enabled: false, niceValue: 10 })).toBe(`${nofile} && claude`);
  });

  it.each([[-100, -20], [-20, -20], [-5, -5], [0, 0], [10, 10], [19, 19], [50, 19]])(
    'renders requested priority %s as %s',
    (niceValue, expected) => {
      expect(muxStartupProgram('claude', { enabled: true, niceValue })).toBe(`${nofile} && nice -n ${expected} claude`);
    },
  );

  it('passes the rendered provider program through as one shell program', () => {
    const command = 'bash -c "echo hello | grep h > /tmp/out"';
    expect(muxStartupProgram(command, { enabled: true, niceValue: 10 })).toBe(`${nofile} && nice -n 10 ${command}`);
  });
});
