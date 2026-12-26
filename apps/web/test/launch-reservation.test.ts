import { expect, it } from 'vitest';
import { nativeOffice } from '../src/owner-auth/native-module.js';
import { runSessionEffects } from '../src/rust-front/session-effects.js';

const expiry = 120_000;

const registry = () => new (nativeOffice().OfficeLaunchFlights)();

function reserve(flights: ReturnType<typeof registry>, now = 0) {
  const { claim } = flights.claim('employee', 'thread', now);
  if (!claim) throw new Error('Expected an employee launch reservation');
  return claim;
}

it('expires preparation at the deadline and releases a known refusal', () => {
  const flights = registry();
  const claim = reserve(flights);
  expect(flights.current(claim, expiry - 1)).toBe(true);
  expect(flights.current(claim, expiry)).toBe(false);
  expect(flights.reserveSessionCreation(claim, expiry)).toBeFalsy();
  expect(flights.release(claim)).toBe(true);
  expect(flights.retainUnconfirmed(claim)).toBe('ownership-lost');
});

it('holds an unknown effect past expiry and refuses release', () => {
  const flights = registry();
  const claim = reserve(flights);
  expect(flights.retainUnconfirmed(claim)).toBe('held');
  expect(flights.release(claim)).toBe(false);
  expect(flights.claim('employee', undefined, expiry * 2).refusal).toBe('employee-busy');
});

it('a stale operation cannot change a successor reservation', () => {
  const flights = registry();
  const old = reserve(flights);
  const next = reserve(flights, expiry);
  expect(flights.retainUnconfirmed(old)).toBe('ownership-lost');
  expect(flights.release(old)).toBe(false);
  expect(flights.current(next, expiry)).toBe(true);
  expect(flights.release(next)).toBe(true);
});

it('runs ordinary creation effects once and preserves dispatch across the preparation deadline', async () => {
  const flights = registry();
  const claim = reserve(flights);
  const driver = flights.reserveSessionCreation(claim, 0);
  const effects: string[] = [];
  let now = 0;
  expect(await runSessionEffects(driver, turn => flights.authorizeLaunchTurn(claim, turn, true, now), {
    'claim-intent': () => { effects.push('intent'); },
    'register-session': () => { effects.push('register'); },
    'prepare-listeners': () => {
      effects.push('listeners');
      now = expiry * 2;
      expect(flights.current(claim, now)).toBe(true);
    },
    publish: () => { effects.push('publish'); },
  })).toBe(true);
  expect(effects).toEqual(['intent', 'register', 'listeners', 'publish']);
  expect(flights.reserveSessionCreation(claim, now)).toBeFalsy();
  expect(flights.release(claim)).toBe(true);
});
