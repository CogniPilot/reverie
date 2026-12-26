import { describe, it, expect, vi, afterEach } from 'vitest';
import { mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { DEFAULT_EMPLOYEE_ALERT_MODE, EmployeeAlertModes, MAX_ALERT_LEASE_MS } from '../src/employee-alert-mode.js';

afterEach(() => vi.restoreAllMocks());

const start = 1000000;

/** An owner preference of Vibrate, then the employee's own Ring lease for an hour. */
function prepared() {
  let now = start;
  const dir = mkdtempSync(join(tmpdir(), 'alert-commit-'));
  const leases = join(dir, 'employee-alert-modes.json');
  const preferences = join(dir, 'employee-alert-preferences.json');
  const clock = () => now;
  const modes = new EmployeeAlertModes(dir, clock);
  modes.prefer('employee-a', 'vibrate');
  modes.set('employee-a', 'ring', 60 * 60 * 1000);
  modes.set('employee-b', 'silent', 60 * 60 * 1000);
  return {
    leases,
    preferences,
    modes,
    advance: (ms: number) => (now += ms),
    reopen: () => new EmployeeAlertModes(dir, clock),
  };
}

const mode = (modes: EmployeeAlertModes) => modes.effective('employee-a', DEFAULT_EMPLOYEE_ALERT_MODE);

describe("an owner's phone choice commits in one write", () => {
  it('a committed preference wins if its superseded lease is still on disk', () => {
    const p = prepared();
    const leasesBefore = readFileSync(p.leases, 'utf8');
    p.modes.prefer('employee-a', 'silent');
    writeFileSync(p.leases, leasesBefore);
    expect(mode(p.modes)).toEqual({ mode: 'silent', source: 'preference' });
    expect(mode(p.reopen())).toEqual({ mode: 'silent', source: 'preference' });
    p.advance(60 * 60 * 1000);
    expect(mode(p.reopen())).toEqual({ mode: 'silent', source: 'preference' });
  });

  it('keeps the newest choice first when the clock goes back', () => {
    const p = prepared();
    const leasesBefore = readFileSync(p.leases, 'utf8');
    p.modes.prefer('employee-a', 'silent');
    writeFileSync(p.leases, leasesBefore);
    const stamp = () => JSON.parse(readFileSync(p.preferences, 'utf8')).employees['employee-a'].at as number;
    const first = stamp();
    p.advance(-10000);
    // The old Ring lease is still on disk; the later owner choice must still order after it.
    p.modes.prefer('employee-a', 'vibrate');
    expect(stamp()).toBeGreaterThan(first);
    expect(mode(p.modes)).toEqual({ mode: 'vibrate', source: 'preference' });
    expect(mode(p.reopen())).toEqual({ mode: 'vibrate', source: 'preference' });
    // A lease set later, with the clock still behind, applies over it, then the preference returns.
    p.modes.set('employee-a', 'ring', 1000);
    expect(mode(p.reopen())).toMatchObject({ mode: 'ring', source: 'lease', then: 'vibrate' });
    p.advance(1000);
    expect(mode(p.reopen())).toEqual({ mode: 'vibrate', source: 'preference' });
  });

  it("applies at once, removes only that employee's lease, and survives a restart", () => {
    const p = prepared();
    p.modes.prefer('employee-a', 'silent');
    expect(mode(p.modes)).toEqual({ mode: 'silent', source: 'preference' });
    expect(Object.keys(JSON.parse(readFileSync(p.leases, 'utf8')))).toEqual(['employee-b']);
    const reopened = p.reopen();
    expect(mode(reopened)).toEqual({ mode: 'silent', source: 'preference' });
    expect(reopened.get('employee-b')?.mode).toBe('silent');
  });

  it('a lease set after the preference applies, even in the same millisecond, then the preference returns', () => {
    const p = prepared();
    p.modes.prefer('employee-a', 'silent');
    p.modes.set('employee-a', 'ring', 1000);
    expect(mode(p.modes)).toMatchObject({ mode: 'ring', source: 'lease', then: 'silent' });
    expect(mode(p.reopen())).toMatchObject({ mode: 'ring', source: 'lease', then: 'silent' });
    // And a preference in that same millisecond ends that lease again.
    p.modes.prefer('employee-a', 'vibrate');
    expect(mode(p.reopen())).toEqual({ mode: 'vibrate', source: 'preference' });
    p.modes.set('employee-a', 'ring', 1000);
    p.advance(1000);
    expect(mode(p.reopen())).toEqual({ mode: 'vibrate', source: 'preference' });
  });

  it("orders an older console's lease, which has no start time, by the earliest it could have begun", () => {
    const p = prepared();
    p.modes.prefer('employee-a', 'silent');
    const at = start + 1;
    p.advance(5000);
    // Written after the preference by a console that predates it: Ring for the full eight hours.
    const later = { 'employee-a': { mode: 'ring', until: start + 5000 + MAX_ALERT_LEASE_MS } };
    writeFileSync(p.leases, JSON.stringify(later));
    expect(mode(p.reopen())).toMatchObject({ mode: 'ring', source: 'lease', then: 'silent' });
    // One that could have begun before the preference does not override it.
    const unclear = { 'employee-a': { mode: 'ring', until: at + MAX_ALERT_LEASE_MS } };
    writeFileSync(p.leases, JSON.stringify(unclear));
    expect(mode(p.reopen())).toEqual({ mode: 'silent', source: 'preference' });
  });

  it('refuses a preferences file of another version or shape', () => {
    vi.spyOn(console, 'error').mockImplementation(() => {});
    const p = prepared();
    for (const stored of [
      { 'employee-a': 'silent' },
      { schema: 2, employees: {} },
      { schema: 1, employees: { 'employee-a': { mode: 'silent' } } },
      { schema: 1, employees: [] },
    ]) {
      writeFileSync(p.preferences, JSON.stringify(stored));
      expect(() => p.reopen().reload()).toThrow();
    }
  });
});

describe('phone modes after the clock was set back', () => {
  it('starts with a lease that ends more than eight hours ahead, ending it at most eight hours from now', () => {
    const dir = mkdtempSync(join(tmpdir(), 'alert-clock-'));
    const leases = join(dir, 'employee-alert-modes.json');
    const now = 1_000_000_000;
    writeFileSync(
      leases,
      JSON.stringify({
        'employee-a': { mode: 'silent', until: now + 3 * MAX_ALERT_LEASE_MS, since: now + 2 * MAX_ALERT_LEASE_MS },
      })
    );
    const modes = new EmployeeAlertModes(dir, () => now);
    expect(modes.held).toBe(false);
    expect(modes.get('employee-a')).toEqual({ mode: 'silent', until: now + MAX_ALERT_LEASE_MS });
  });
});
