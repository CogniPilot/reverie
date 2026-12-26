import { expect, it } from 'vitest';
import { ownCredentialStatus, OwnCredentialStatusSchema } from '../src/publication-credential-status.js';

const ID = '44444444-4444-4444-8444-444444444444';
const FOREIGN = '55555555-5555-4555-8555-555555555555';
const actor = { employeeId: 'employee-one', sessionId: 'own-session', ids: [ID] };
const row = { id: ID, name: 'release', repositories: ['example/project'], createdAt: 1, updatedAt: 1 };
const report = () => ownCredentialStatus(actor, [row]);

it('projects only current own registration/grant facts without free-form/provider fields', () => {
  const status = ownCredentialStatus(actor, [
    { ...row, token: 'SECRET-SENTINEL', label: '/private/credential.token', expiresAt: 1 } as typeof row,
    { ...row, id: FOREIGN, name: 'foreign-release' },
  ]);
  expect(status.credentials).toEqual([
    {
      id: ID,
      name: 'release',
      repositories: ['example/project'],
      registration: 'registered',
      grant: 'current',
      expiry: { state: 'unknown', reason: 'not-recorded' },
      repositoryAccess: { state: 'not-verified', basis: 'owner-declared-labels' },
    },
  ]);
  expect(JSON.stringify(status)).not.toMatch(/SECRET|private|foreign-release|expiresAt|createdAt/);
});
it('distinguishes missing own registration from no own grant without enumerating other names', () => {
  expect(ownCredentialStatus(actor, []).credentials).toEqual([
    expect.objectContaining({
      id: ID,
      registration: 'missing',
      grant: 'unavailable',
      repositories: [],
    }),
  ]);
  expect(ownCredentialStatus({ ...actor, ids: [] }, [row]).credentials).toEqual([]);
});
it('does not infer expiry or repository authentication from old timestamps or registration', () => {
  const status = report();
  expect(status.credentials[0]!.expiry).toEqual({ state: 'unknown', reason: 'not-recorded' });
  expect(status.credentials[0]!.repositoryAccess.state).toBe('not-verified');
});
it.each(['duplicate-grant', 'duplicate-registration', 'bad-name', 'path-repository'])(
  'refuses invalid/ambiguous own metadata: %s',
  (mode) => {
    expect(() =>
      ownCredentialStatus(
        { ...actor, ids: mode === 'duplicate-grant' ? [ID, ID] : [ID] },
        mode === 'duplicate-registration'
          ? [row, row]
          : [
              {
                ...row,
                name: mode === 'bad-name' ? '/secret/name' : row.name,
                repositories: mode === 'path-repository' ? ['/private/token'] : row.repositories,
              },
            ]
      )
    ).toThrow();
  }
);

// The command that reads this report is native: crates/reverie-agent-cli/src/credentials/status/tests.rs.
it('status schema cannot declare a missing registration current or claim non-expiry', () => {
  expect(
    OwnCredentialStatusSchema.safeParse({
      ...report(),
      credentials: [
        {
          ...report().credentials[0],
          registration: 'missing',
          grant: 'current',
        },
      ],
    }).success
  ).toBe(false);
  expect(
    OwnCredentialStatusSchema.safeParse({
      ...report(),
      credentials: [
        {
          ...report().credentials[0],
          expiry: { state: 'valid' },
        },
      ],
    }).success
  ).toBe(false);
});
