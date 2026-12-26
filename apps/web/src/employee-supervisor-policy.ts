/**
 * @fileoverview The office recovery supervisor's decision core (pure).
 *
 * The office records what every employee SHOULD be doing (`desiredRunning`, `onVacation`, the runtime recipe and
 * the laptop record) and can read what each one IS doing. This module turns one employee's observation into exactly
 * one condition from a closed set, one plain sentence, and the next step of a fixed, bounded repair ladder.
 *
 * Nothing here performs an effect, reads a clock or holds state: the driver (`employee-supervisor.ts`) supplies the
 * observation, the persisted history and the time, and runs the step through the same service methods the owner's
 * routes call. A condition, a sentence and an action name are DATA; none of them authorizes the action they name.
 *
 * Unknown input is never acted on at once. A laptop code this table does not list is watched first; only when it
 * has stood for `unrecognizedAfterMs` is the laptop treated as held, and then under every rule of a rebuild.
 *
 * No path ends for good. A ladder whose rungs are all used starts again `ladderRestartMs` after its last attempt
 * (`ladderRestartAt`), and a limit says when it lifts. The office says that it will not act in one case only: the
 * owner switched that kind of step off in the company settings.
 */

import { CROSS_ACCOUNT_OWNER_ACTION, type DecisionAge } from './session-first-run-screens.js';
import { nativeOffice } from './owner-auth/native-module.js';

/** Closed set. `needs-owner` covers every recognized state that only a person (or a granted agent) may settle. */
export type SupervisorCondition =
  | 'healthy'
  | 'starting'
  | 'waiting-first-run-screen'
  | 'stuck-first-run-screen'
  | 'needs-sign-in'
  | 'needs-owner'
  | 'provider-exited'
  | 'viewer-lost'
  | 'held-retryable'
  | 'held-needs-rebuild'
  | 'laptop-not-started'
  | 'move-in-progress'
  | 'move-held-retryable'
  | 'move-held-dead-end'
  | 'owner-stopped'
  | 'unknown';

/** Every effect the supervisor can ask for, least destructive first. */
export type SupervisorAction =
  | 'resend-continuation'
  | 'apply-standing-limits'
  | 'start-continuation'
  | 'continue-move'
  | 'reconnect-viewer'
  | 'replace-sign-in'
  | 'relaunch-provider'
  | 'abandon-move'
  | 'rebuild-laptop';

/** `retry` repeats or reconnects and discards nothing. `repair` gives something up (a held move, a laptop). */
export type SupervisorTier = 'retry' | 'repair';

export interface SupervisorRung {
  readonly tier: SupervisorTier;
  /** Attempts per episode (an episode ends once the employee has been healthy for `healthyResetMs`). */
  readonly maxAttempts: number;
  /** The condition must have lasted this long before the first attempt. */
  readonly dwellMs: number;
  /** Wait after attempt N before attempt N+1; the last value repeats. */
  readonly backoffMs: readonly number[];
  /** After the last attempt, how long its outcome is watched before the next rung is considered. */
  readonly escalateAfterMs: number;
}

export interface SupervisorPolicy {
  readonly ladder: Readonly<Record<SupervisorAction, SupervisorRung>>;
  /** Automatic rebuilds of one laptop per rolling day, across episodes. */
  readonly rebuildsPerDay: number;
  /** Continuously healthy this long ends the episode and clears its attempt counts. */
  readonly healthyResetMs: number;
  /**
   * A laptop that has been starting or between states this long is treated as held, and a read that could not say
   * what runs in a laptop for this long is treated as one that found an agent.
   */
  readonly stalledAfterMs: number;
  /** A laptop an agent may run in is rebuilt only after that agent's pane has been idle and silent this long. */
  readonly heldInputIdleMs: number;
  /**
   * An agent parked on a start-up screen is started again this long after work was first seen left running in its
   * pane. Such an agent has no conversation that could have started any.
   */
  readonly heldInputTurnMs: number;
  /**
   * Work an agent left running after its turn (a monitor, a background shell) is waited for until this long after
   * the office first saw it, before the laptop is rebuilt with it still running.
   */
  readonly backgroundGraceMs: number;
  /** A ladder whose rungs are all used starts again this long after its last attempt. */
  readonly ladderRestartMs: number;
  /**
   * A laptop whose agent is parked on a provider start-up screen may be rebuilt again this long after its last
   * rebuild, once the limit of rebuilds per day is spent. Such an agent never reached its composer, so the rebuild
   * discards no conversation and no turn. The same holds for a ready laptop whose agent has exited: no turn runs in
   * it, and the conversation is saved in the home directory a rebuild keeps.
   */
  readonly parkedRebuildAfterMs: number;
  /** A laptop code the office does not recognize is treated as a hold once it has stood this long. */
  readonly unrecognizedAfterMs: number;
  /**
   * A laptop that has to be rebuilt while the office cannot read its agent's pane at all is rebuilt once the
   * problem has stood this long.
   */
  readonly blindRebuildMs: number;
  /**
   * A stored home the office could not read is waited for and read again. Once it has not been readable for this
   * long without a break, the report says what is needed; the office still never rebuilds by the recorded path.
   */
  readonly storedHomeUnreadMs: number;
  /**
   * A shared pool that has been stopped this long without a break, while the office looked at it every minute, is
   * said in the report of every employee who waits for it, with the code of what stands in the way. The office
   * goes on looking and recovers the pool by itself once that clears.
   */
  readonly poolStuckMs: number;
  /**
   * A shared pool the office could not read holds a laptop set-up and a rebuild back for this long, so that no
   * attempt is spent while the office is still finding out whether the pool is stopped. After that they go on as
   * they would without the look: a pool that cannot be read is never taken for one that is stopped.
   */
  readonly poolUnreadGraceMs: number;
}

const SECOND = 1000;
const MINUTE = 60 * SECOND;

/**
 * The repair ladder as data. Reasons for the defaults:
 *
 * - Retries are cheap and guarded by the operation they repeat (an unknown outcome is never repeated there), so they
 *   start within a minute and are spaced out; four re-sends cover the helper's own three-writer budget per request.
 *   A request that was refused with a code only a fresh laptop settles is the exception: see `resendAnswered`.
 * - A viewer is first left to the laptop runtime's own ten-second reconnect; the supervisor only adds a nudge.
 * - A sign-in the laptop is missing is put back at once. It replaces one file the client at the sign-in screen is
 *   waiting for and gives nothing up, so it is a retry: it also runs with automatic repairs switched off.
 * - Abandoning a move waits 15 minutes on the SAME error and three failed continues: a move that only needed time
 *   or one more read has finished by then, and abandoning writes the journal only (nothing is stopped or removed).
 *   Every held move ends there, whatever stopped it: a move is never kept for the owner. A move that waits for
 *   something outside itself is given longer first (see `SUPERVISOR_MOVE_POLICY`).
 * - A rebuild discards a laptop, so it waits longest, runs at most twice per episode and twice per day, and is
 *   never chosen in the middle of a turn of an agent that runs in that laptop (see `rebuildGate`).
 * - The first laptop to be rebuilt while its agent runs was one whose office terminal has its input held for good
 *   (see `heldInputRebuildGate`). The
 *   office can never type to that agent again and no reconnect gives the terminal back, so once the agent's turn
 *   has ended, keeping it gains nothing. Such a laptop is rebuilt while its agent runs, but never in the middle of a
 *   turn: the pane must have been idle and silent for two minutes. The office terminal calls a pane idle after a few
 *   silent seconds and a look at the screen; two more minutes cover a pause between two tool calls that this look
 *   missed, while a working agent redraws its pane every second. A turn the office can see is waited for, however
 *   long it lasts, and nobody is asked. An agent that ended its turn with work left running (a monitor, a
 *   background shell) is given four hours from when the office first saw that work: the jobs agents leave running
 *   on this machine are builds and test runs of one to three hours, their output lands in the home directory a
 *   rebuild keeps, and the laptops this rule serves either go on working meanwhile or cannot be reached with or
 *   without the wait. A shell that never ends does not keep a laptop for good. The clock is the work's own: it
 *   does not start with the problem, so a job that began late is not cut short for a problem that began early.
 *   An agent parked on a start-up screen has no conversation that could have started any work, and keeps the
 *   thirty minutes this wait used to be.
 * - The same rule, with the same times, serves every other laptop that only a rebuild settles while an agent still
 *   runs in it (`betweenTurnsGate`). It is rebuilt between the agent's turns and never in the middle of one.
 * - An agent parked on a provider start-up screen (a sign-in, a first-run screen the office could not answer) is in
 *   no turn at all: it never reached its composer. It is started again, by a relaunch where the office has one and
 *   otherwise by a rebuild, under that same rule, and only on proof that the screen is really up (see
 *   `parkedScreenGate`).
 * - A pane the office cannot read at all is the hard case: after an office restart there is no terminal object for
 *   a session whose input is held, and a process the office did not start was never attached. Waiting for a reading
 *   that cannot come would leave the employee out of reach for good, so the laptop is rebuilt two hours after the
 *   problem was first seen. Two hours is four times the thirty minutes an ordinary turn is given, so only an
 *   unusually long turn can be cut short, and what such a turn loses is its unfinished step: the home directory and
 *   the conversation saved in it are kept, and the fresh laptop continues that conversation. A read made inside the
 *   laptop is asked first, and a laptop it shows to be empty is rebuilt without this wait.
 * - A code the office does not recognize may be a state of a newer laptop runtime that settles by itself. It is
 *   watched for thirty minutes, twice the time after which a recognized wait is called stalled, and only then
 *   treated as a hold.
 * - Limits that the owner approved for the other employees are given to an employee who has none after one minute:
 *   the step writes a record and stops nothing.
 * - A ladder that has used every rung starts again six hours after its last attempt. That is four rounds a day of
 *   steps that are cheap or guarded; the rebuild keeps its own limit of two per day across rounds.
 * - One exception to that limit: an agent parked on a start-up screen loses nothing to a rebuild, and a day without
 *   any step would leave the employee out of the office for that day. Once the two rebuilds of the day are spent,
 *   such a laptop may be rebuilt again three hours after its last rebuild (`parkedRebuildAfterMs`). With the round
 *   of six hours that is at most about five rebuilds a day, every one of them still under every proof of a parked
 *   agent and the office-wide spacing of rebuilds of a laptop an agent may run in.
 * - The same exception, with the same three hours, holds for a ready laptop whose agent has exited
 *   (`exitedRebuildLimit`). The office has no step that starts an agent again inside its laptop, so the rebuild is
 *   the only way back, and it is made only once a read shows no agent in the laptop and the work left beside one has
 *   had its time. An agent that ended three times in a day was otherwise left out of the office until the first
 *   rebuild was a day old, which on 2026-12-07 was more than seven hours.
 */
export const SUPERVISOR_POLICY: SupervisorPolicy = {
  ladder: {
    'resend-continuation': {
      tier: 'retry',
      maxAttempts: 4,
      dwellMs: 20 * SECOND,
      backoffMs: [30 * SECOND, 2 * MINUTE, 5 * MINUTE],
      escalateAfterMs: 2 * MINUTE,
    },
    'apply-standing-limits': {
      tier: 'repair',
      maxAttempts: 2,
      dwellMs: MINUTE,
      backoffMs: [5 * MINUTE],
      escalateAfterMs: MINUTE,
    },
    'start-continuation': {
      tier: 'retry',
      maxAttempts: 3,
      dwellMs: 20 * SECOND,
      backoffMs: [MINUTE, 5 * MINUTE],
      escalateAfterMs: 2 * MINUTE,
    },
    'continue-move': {
      tier: 'retry',
      maxAttempts: 3,
      dwellMs: MINUTE,
      backoffMs: [2 * MINUTE, 5 * MINUTE],
      escalateAfterMs: 3 * MINUTE,
    },
    'reconnect-viewer': {
      tier: 'retry',
      maxAttempts: 6,
      dwellMs: 45 * SECOND,
      backoffMs: [30 * SECOND, MINUTE, 2 * MINUTE, 5 * MINUTE, 10 * MINUTE],
      escalateAfterMs: 5 * MINUTE,
    },
    'replace-sign-in': {
      tier: 'retry',
      maxAttempts: 3,
      dwellMs: 0,
      backoffMs: [MINUTE, 5 * MINUTE],
      escalateAfterMs: 3 * MINUTE,
    },
    'relaunch-provider': {
      tier: 'retry',
      maxAttempts: 2,
      dwellMs: 30 * SECOND,
      backoffMs: [2 * MINUTE],
      escalateAfterMs: 2 * MINUTE,
    },
    'abandon-move': {
      tier: 'repair',
      maxAttempts: 2,
      dwellMs: 15 * MINUTE,
      backoffMs: [5 * MINUTE],
      escalateAfterMs: MINUTE,
    },
    'rebuild-laptop': {
      tier: 'repair',
      maxAttempts: 2,
      dwellMs: 3 * MINUTE,
      backoffMs: [15 * MINUTE],
      escalateAfterMs: 10 * MINUTE,
    },
  },
  rebuildsPerDay: 2,
  healthyResetMs: 10 * MINUTE,
  stalledAfterMs: 15 * MINUTE,
  heldInputIdleMs: 2 * MINUTE,
  heldInputTurnMs: 30 * MINUTE,
  ladderRestartMs: 6 * 60 * MINUTE,
  parkedRebuildAfterMs: 3 * 60 * MINUTE,
  unrecognizedAfterMs: 30 * MINUTE,
  blindRebuildMs: 2 * 60 * MINUTE,
  storedHomeUnreadMs: 30 * MINUTE,
  poolStuckMs: 15 * MINUTE,
  poolUnreadGraceMs: 15 * MINUTE,
  backgroundGraceMs: 4 * 60 * MINUTE,
};

/** The two owner switches. Both off means the supervisor only describes what it sees. */
export interface SupervisorFlags {
  /** Observe, retry and reconnect. */
  readonly enabled: boolean;
  /**
   * Abandon a dead-end move, rebuild a laptop (at once when nothing runs in it, otherwise between its agent's
   * turns or while its agent is parked on a provider start-up screen), and give an employee who has no approved
   * limits the owner's standing default.
   */
  readonly autoRepair: boolean;
  /** The office can relaunch an exited agent inside its running laptop. */
  readonly relaunchAvailable: boolean;
  /** The office can put the sign-in of a plan back into a laptop that lost it. */
  readonly signInRepairAvailable?: boolean;
}

/**
 * A plain fact about an employee's running laptop, read inside it: whether anything of the employee runs there
 * besides the agent and the laptop's own fixed processes (a job that was started detached, a tmux server of
 * their own). A rebuild would end it. `unknown`: the read could not be made or gave no answer, which is never
 * `false`. With `true`: how many such processes, and the names of up to five. `cpu`: what the whole laptop used
 * of the CPU between this read and the one before it, when there was one. `at`: when it was read.
 */
export interface SupervisorOtherWork {
  readonly otherWork: true | false | 'unknown';
  /** The laptop operation, and its container, that the read was made in. A reading of another laptop says nothing. */
  readonly operationId?: string;
  readonly containerId?: string;
  readonly processes?: number;
  readonly names?: readonly string[];
  readonly cpu?: { readonly usedMs: number; readonly overMs: number };
  readonly at: number;
}

export type SupervisorProviderPresence = 'running' | 'exited' | 'absent' | 'no-laptop' | 'unknown';

export type SupervisorBusy =
  | 'continuation-flight'
  | 'laptop-operation'
  | 'owner-stop-pending'
  | 'recovery-pending'
  | 'lifecycle-in-progress'
  | 'publication-unconfirmed'
  | 'view-restoring';

export type SupervisorTurn = 'working' | 'idle' | 'unknown';

/**
 * What a step asks to be proved again, last, before it runs.
 * - `no-agent-running`: a fresh read inside the laptop finds no agent.
 * - `terminal-input-held`: the office terminal's input is still held and its pane still shows no turn in progress.
 * - `agent-between-turns`: an agent may run in the laptop, and the office terminal still shows its pane idle: no
 *   turn is in progress.
 * - `agent-unreadable`: the office has no reading of the pane and `blindRebuildMs` has passed. Beside one of the
 *   two above it lifts their demand for an idle pane; a pane that is read and shows a turn in progress still stops
 *   the step.
 * - `laptop-held`: the laptop's own read still says it is held or unfinished.
 * - `agent-parked-at-screen`: the office terminal still shows the agent on a provider start-up screen, proved by
 *   more than the screen's words, and its pane still shows no turn in progress. An agent there never reached its
 *   composer, so a relaunch or a rebuild discards no conversation.
 * - `stored-home`: nothing runs in the laptop, and a read of its stored HOME and Nix directories
 *   (`laptop.storedHome`) found nothing against them. A new laptop is bound to the same paths, so the step is not
 *   taken while they no longer hold the recorded directories. It allows no discard of anything that runs.
 * - `gpu-returned`: the laptop was made without the deployment's GPU, and the office's one try of the GPU at a
 *   time is taken for this rebuild now (`DockerWorkerGpuAvailability.claimReturn`). It allows no discard of
 *   anything that runs; beside it, `agent-between-turns` does.
 *
 * `terminal-input-held`, `agent-between-turns`, `agent-unreadable` and `agent-parked-at-screen` are the only
 * reasons for which a rebuild may discard a laptop its agent runs in.
 */
export type SupervisorPrecondition =
  | 'no-agent-running'
  | 'terminal-input-held'
  | 'agent-between-turns'
  | 'agent-unreadable'
  | 'laptop-held'
  | 'agent-parked-at-screen'
  | 'stored-home'
  | 'gpu-returned'
  /** The laptop's reverie client cannot follow the office's own (worker-client-refresh.ts). */
  | 'client-behind';

/** The proofs that allow a rebuild to discard the one recorded laptop while an agent may run in it. */
export const SUPERVISOR_OCCUPIED_PROOFS: readonly SupervisorPrecondition[] = [
  'terminal-input-held',
  'agent-between-turns',
  'agent-unreadable',
  'agent-parked-at-screen',
];

/**
 * The stored HOME and Nix directories of a finished laptop that is stopped, compared with what its storage holder
 * recorded. `verified`: the same directories (under a new device number only when the office could prove or was
 * granted that). `unchecked`: there is no stopped, finished laptop to compare, or this office has no verifier.
 * `renumbered`: unchanged directories on a device number that nothing accepts. `different`: other directories.
 * `changed`: the verifier refused the recorded directories, and the office could not read whether only the device
 * number changed. `unknown`: the office could not tell. It is never taken for `verified` or `unchecked`.
 *
 * Three kinds of answer follow from these and are never mixed. Confirmed the same (`verified`): the laptop is
 * rebuilt. Confirmed not the same (`renumbered`, `different`, `changed`): it is never rebuilt on what is there.
 * Could not tell (`unknown`): the office waits and reads again. `unchecked` is the office that is configured
 * with no verifier at all, which rebuilds by the recorded path as it did before any check existed.
 */
export type SupervisorStoredHome = 'verified' | 'unchecked' | 'renumbered' | 'different' | 'changed' | 'unknown';

/** Why a stored home was found `renumbered`, or why the read could not tell (`unknown`). A closed set. */
export type SupervisorStoredHomeCause =
  | 'no-record-no-grant'
  | 'record-names-other-directories'
  | 'not-one-ext4-filesystem'
  | 'record-unreadable'
  | 'verifier-refused'
  | 'absent-no-record-no-grant'
  | 'absent-record-unreadable'
  | 'grant-withdrawn'
  | 'grant-names-other-directories'
  | 'absent-grant-withdrawn'
  | 'verifier-image-missing'
  | 'verifier-lacks-command'
  | 'verifier-timed-out'
  | 'verifier-failed'
  | 'receipt-unreadable'
  | 'laptop-unreadable'
  | 'read-refused';

/** Everything the office can read about one employee, already reduced to plain values. */
export interface SupervisorObservation {
  readonly employeeId: string;
  readonly name: string;
  readonly desiredRunning: boolean | undefined;
  readonly onVacation: boolean;
  readonly bindingMigration: boolean;
  /** The employee runs in a Docker laptop under the boxed runtime. Others are only described. */
  readonly boxed: boolean;
  /** Owner-facing name of the plan or model the employee should run on. */
  readonly planLabel?: string;
  /** Whether the office reports that plan signed in. `undefined` when it does not know. */
  readonly planSignedIn?: boolean;
  /**
   * Whether the last read of that plan's sign-in copies found a usable one in this employee's laptop. `undefined`
   * when no recent read says. Read for an employee at a sign-in screen only.
   */
  readonly laptopSignedIn?: boolean;
  readonly session: {
    readonly available: boolean;
    readonly runtimeHealth: 'healthy' | 'dead' | 'disconnected' | 'unknown';
    readonly viewerHealth: 'connected' | 'disconnected' | 'unknown';
    readonly providerHealth?: 'healthy' | 'dead' | 'unknown';
    /** The provider start-up screen the session is parked on, when the scanner names one. */
    readonly startupScreen?: {
      readonly label: string;
      readonly kind: 'first-run' | 'credential' | 'decision';
      readonly answering: boolean;
      /**
       * How the office knows the screen is up: its live widget on the frame, or a launch of this office that has
       * not reached its composer. Absent when only the screen's words were read, which a conversation that quotes
       * the screen shows as well; nothing is then restarted for it.
       */
      readonly proof?: 'widget' | 'launch';
      /**
       * The screen is the provider's usage-limit menu, and this is when the limit it states resets (epoch ms). A
       * fresh start shows the same menu until then.
       */
      readonly resetAt?: number;
      readonly decisionAge?: DecisionAge;
    };
    /**
     * The office can never type into this terminal again: an input it may have sent was never confirmed, and
     * neither health nor a new client clears that. Absent while the terminal takes input.
     */
    readonly inputHeld?: boolean;
    /**
     * What the office terminal shows of the agent's turn: `working` while one is in progress, `idle` once it has
     * ended, `unknown` (or absent) while the office is not reading the pane. Never read as idle.
     */
    readonly turn?: SupervisorTurn;
    /** Since when this office process has seen the pane idle and silent. Reported with `turn: 'idle'`. */
    readonly idleSince?: number;
    /** The idle pane says its agent left work running: a monitor or a background shell. Reported with `turn: 'idle'`. */
    readonly background?: boolean;
    /** The idle pane's footer says its agent is not signed in (`readSignedOutPane`). Reported with `turn: 'idle'`. */
    readonly signedOut?: boolean;
  };
  readonly laptop: {
    readonly record: { readonly phase: string; readonly version: number; readonly operationId: string } | null;
    /** The employee carries a published laptop binding. */
    readonly bound: boolean;
    readonly policyApproved: boolean;
    /** State of the stopped source a new set-up would start from. Read only while there is no record. `outdated`:
     * it has never been started and was made for an earlier laptop image, so this office cannot start it. */
    readonly source?: 'stopped' | 'running' | 'absent' | 'outdated' | 'unknown';
    /** The runtime's own last attempt to attach the office terminal. */
    readonly restoration?: { readonly state: 'attached' } | { readonly state: 'held'; readonly code: string };
    /** A fresh read of the set-up operation, in the shape the owner's observe route returns. */
    readonly continuation?: {
      readonly state: 'ready' | 'pending' | 'held';
      readonly phase: string;
      readonly code?: string;
      readonly allowedActions: readonly string[];
      /** One sentence about how the agent ended, when the laptop kept that evidence. */
      readonly providerExit?: string;
      readonly message?: string;
      /**
       * A ready laptop that was made without the deployment's GPU, because the container engine refused it
       * (docker-worker-gpu-availability.ts). `returnDue`: the GPU may be tried again now, by a rebuild between the
       * agent's turns. `reason`: why it was refused. `retryAt`: when it is tried again, while it is not due.
       */
      readonly gpu?: {
        readonly withheld: true;
        readonly returnDue: boolean;
        readonly reason?: string;
        readonly retryAt?: number;
      };
    };
    /** Fresh positive read of what runs in the laptop. Only made before a rebuild is decided. */
    readonly provider?: SupervisorProviderPresence;
    /** An owner-approved laptop layout is on record for this employee. */
    readonly templateOnRecord: boolean;
    /**
     * The owner's standing defaults (company setting `supervisorStandingDefaults`): whether they are switched on,
     * and whether resource limits and a laptop layout that the owner approved for the other employees exist to give
     * to an employee who has none of their own. Absent where the office has no laptops.
     */
    readonly standing?: { readonly enabled: boolean; readonly limits: boolean; readonly layout: boolean };
    /**
     * Whether anything of the employee runs in their running laptop besides the agent and the laptop's own fixed
     * processes, by a read made inside the laptop: see `SupervisorOtherWork`. `true` is treated exactly like
     * work the pane shows its agent left running, and so is `unknown`: a read that could not say is never taken
     * for "nothing else runs" (`mayHoldOtherWork`). Absent, as where the office cannot read inside a laptop,
     * says nothing: it starts no wait and ends none. Present from the read of what runs in the laptop until a later read replaces it or it has gone stale.
     */
    readonly otherWork?: SupervisorOtherWork['otherWork'];
    /** Everything that read reported. Data for reports; no rule reads it. */
    readonly otherWorkDetail?: SupervisorOtherWork;
    /** Another laptop of the same box is attached and running, so the shared pool they all use is alive. */
    readonly poolAlive?: boolean;
    /**
     * What the office's own look at the shared pool last found, while no laptop is attached: `up` (its anchor runs
     * and no recovery is open), `down` (the anchor is stopped, as after a host restart, or a recovery is open) or
     * `unknown`. `none`: no laptop record names a pool, so there is none to recover and a laptop set-up creates it.
     * Absent while the office is not looking.
     */
    readonly pool?: 'up' | 'down' | 'unknown' | 'none';
    /** A fresh read of the stopped laptop's stored directories. Only made before a rebuild is decided. */
    readonly storedHome?: SupervisorStoredHome;
    /**
     * With `storedHome`: why (`cause`), since when the office has found exactly this without a break (`since`),
     * and how many reads in a row found it (`reads`).
     */
    readonly storedHomeDetail?: {
      readonly cause?: SupervisorStoredHomeCause;
      readonly since: number;
      readonly reads: number;
    };
    /**
     * With `pool`, while it is not up: since when (`since`), the code of the last look (`code`), the step the
     * office takes next and when (`step`, `stepAt`), the code with which that step was last refused (`refused`),
     * and whether the step needs the owner's switch for repairs while it is off (`repairOff`).
     */
    readonly poolDetail?: {
      readonly since: number;
      readonly code?: string;
      readonly step?: string;
      readonly stepAt?: number;
      readonly refused?: string;
      readonly repairOff?: boolean;
    };
    /** A rebuild of this laptop is recorded but not finished. The same request sent again finishes it. */
    readonly rebuildPending?: boolean;
    /**
     * The employee was hired into the laptop runtime and has no laptop record yet: the start step makes their first
     * laptop's source before it starts the laptop (docker-first-laptop.ts).
     */
    readonly firstLaptop?: boolean;
  };
  /** The employee's open plan move, when there is one. */
  readonly move?: {
    readonly id: string;
    readonly docker: boolean;
    readonly phase: string;
    /** A step of the move is running right now. */
    readonly busy: boolean;
    readonly error?: string;
    readonly allowedActions: readonly string[];
    /**
     * The employee is bound to the move's new session: the move published its new laptop, and the office terminal
     * read for `session` is the one in that laptop. Absent when the office does not know.
     */
    readonly targetBound?: boolean;
    /** The published target is covered by the owner's native cross-account recovery policy. */
    readonly targetDecisionRecovery?: boolean;
    /** The published target's native recovery journal still holds its input. */
    readonly targetRecoveryPending?: boolean;
  };
  /** Another owner of this employee is working; no action may start beside it. */
  readonly busy?: SupervisorBusy;
}

/** The part of the office's own terminal object that says whether it still takes input and what its pane shows. */
export interface SupervisedTerminal {
  readonly pid: number | null;
  readonly status?: string;
  readonly runtimeHealth?: string;
  readonly paneExit?: unknown;
  readonly viewerInputHeld?: boolean;
  readonly paneLifecycleInFlight?: boolean;
  readonly terminalInputHeld?: boolean;
  readonly isWorking?: boolean;
  /** What the pane says its agent left running after its turn (a monitor, a background shell), or nothing. */
  readonly watching?: string | null;
  /** Times, 0 for never: the pane's last output, the end of its last turn, and its last start or attach. */
  readonly lastActivityAt?: number;
  readonly lastPromptTime?: number;
  readonly paneStartedAt?: number;
}

export type SupervisorTerminalReading = Pick<
  SupervisorObservation['session'],
  'inputHeld' | 'turn' | 'idleSince' | 'background'
>;

/** The office is attached to the pane and reading it, so what it says about the agent's turn is first-hand. */
function paneWatched(terminal: SupervisedTerminal): boolean {
  return (
    terminal.pid !== null &&
    typeof terminal.isWorking === 'boolean' &&
    !terminal.paneExit &&
    !terminal.viewerInputHeld &&
    !terminal.paneLifecycleInFlight &&
    terminal.runtimeHealth !== 'disconnected' &&
    terminal.runtimeHealth !== 'dead'
  );
}

/**
 * One office terminal reduced to what a held input is judged by. The observation is built with it and a rebuild
 * reads it again immediately before it is requested, so the two cannot disagree. A terminal that takes input
 * reports nothing.
 *
 * `heldOnRecord` is asked only when the office has no terminal object for the session (after an office restart):
 * the saved session then still says its input is held, and nothing shows the pane, so the turn is unknown.
 */
export function readSupervisedTerminal(
  terminal: SupervisedTerminal | undefined,
  heldOnRecord = false
): SupervisorTerminalReading {
  if (!(terminal ? terminal.terminalInputHeld === true : heldOnRecord)) return {};
  return { inputHeld: true, ...readTerminalTurn(terminal) };
}

/**
 * What one office terminal shows of its agent's turn, whether or not its input is held. It is what every rebuild of
 * a laptop that an agent may run in is judged by: the observation carries it and the step reads it again last.
 * No terminal object, or a pane the office is not attached to and reading, is `unknown` and never idle.
 */
export function readTerminalTurn(
  terminal: SupervisedTerminal | undefined
): Pick<SupervisorTerminalReading, 'idleSince' | 'background'> & { readonly turn: SupervisorTurn } {
  if (!terminal || !paneWatched(terminal)) return { turn: 'unknown' };
  if (terminal.isWorking || terminal.status === 'busy') return { turn: 'working' };
  if (terminal.status !== 'idle') return { turn: 'unknown' };
  const idleSince = Math.max(terminal.lastActivityAt ?? 0, terminal.lastPromptTime ?? 0, terminal.paneStartedAt ?? 0);
  return {
    turn: 'idle',
    ...(idleSince > 0 ? { idleSince } : {}),
    ...(terminal.watching ? { background: true } : {}),
  };
}

/**
 * Does an idle pane say its agent is not signed in? Only the last rows count, where the client writes it after the
 * turn that failed; words further up are history or a quote. False when the pane could not be read.
 */
export function readSignedOutPane(screen: string | null | undefined): boolean {
  return !!screen && nativeOffice().officePaneSignedOut(screen);
}

/** An office terminal that can also say which provider start-up screen its pane is parked on. */
export interface SupervisedScreenTerminal extends SupervisedTerminal {
  /** `shown` is how the terminal knows: by the live `widget`, by its own `launch`, or only by the `words`. */
  startupScreen?(): {
    readonly label: string;
    readonly kind: 'first-run' | 'credential' | 'decision';
    readonly answering: boolean;
    readonly shown?: 'widget' | 'launch' | 'words';
    readonly resetAt?: number;
    readonly decisionAge?: DecisionAge;
  } | null;
}

export type SupervisorScreenReading = Pick<SupervisorObservation['session'], 'startupScreen'>;

/** What `SupervisedScreenTerminal.startupScreen` answers when the pane shows a start-up screen. */
export type SupervisedStartupScreen = NonNullable<ReturnType<NonNullable<SupervisedScreenTerminal['startupScreen']>>>;

/**
 * The provider start-up screen one office terminal shows, when the office knows it by more than its words. The
 * observation is built with it and a step reads it again immediately before it acts. What the pane shows of a turn
 * is read beside it by `readTerminalTurn`, as for every laptop.
 *
 * Nothing is reported for a pane the office is not reading, for an agent that is working, or for a screen the
 * office knows only by its words: none of those is a parked agent.
 */
export function readParkedScreen(
  terminal: SupervisedScreenTerminal | undefined,
  /** The terminal's start-up screen as read just before, off the event loop; by default it is read now. */
  read: (terminal: SupervisedScreenTerminal) => SupervisedStartupScreen | null = (shown) => shown.startupScreen!()
): SupervisorScreenReading {
  if (!terminal?.startupScreen || !paneWatched(terminal) || terminal.status === 'busy') return {};
  let screen: SupervisedStartupScreen | null;
  try {
    screen = read(terminal);
  } catch {
    return {};
  }
  if (!screen || (screen.shown !== 'widget' && screen.shown !== 'launch')) return {};
  return {
    startupScreen: {
      label: screen.label,
      kind: screen.kind,
      answering: screen.answering,
      proof: screen.shown,
      ...(screen.resetAt === undefined ? {} : { resetAt: screen.resetAt }),
      ...(screen.kind === 'decision' && screen.shown === 'widget' && screen.decisionAge
        ? { decisionAge: screen.decisionAge }
        : {}),
    },
  };
}

export interface SupervisorAttempt {
  readonly count: number;
  readonly lastAt: number;
  /** One attempt of this rung was given back at an office start in this round; see `resumeSupervisorHistory`. */
  readonly resumed?: true;
  /**
   * Every attempt counted here was made by an earlier office process, or before the office last saw the shared pool
   * down: none has been made, and come back, since. Set at an office start and when the pool is seen back under a
   * held plan move; ended by the first attempt after that which comes back.
   */
  readonly earlier?: true;
}

/** What the supervisor remembers about one employee. Persisted, so an office restart keeps the ladder. */
export interface SupervisorHistory {
  /** Detail of the problem being worked on; empty while there is none. */
  readonly fingerprint: string;
  /** When that problem was first seen. */
  readonly since: number;
  /** When the employee was last seen to become healthy; cleared by the next problem. */
  readonly healthySince?: number;
  /**
   * Since when the employee has been seen, without a break, in the starting or between-states condition that
   * `transitOf` names. Any other observation ends that run, and so does an office start (`resumeSupervisorHistory`).
   */
  readonly transitSince?: number;
  /** The condition `transitSince` counts; see `transitKey`. */
  readonly transitOf?: string;
  /**
   * Since when this office process has seen the problem `fingerprint` names without a break. `since` says when a
   * problem was first seen, across the moments it reads as starting or healthy and across office restarts, and it
   * paces the steps. This clock is what every bound that allows a laptop to be discarded is measured by
   * (`watchedSince`): time in which the office saw something else, or was not running, does not count.
   */
  readonly watchSince?: number;
  /**
   * Since when an idle pane of this employee has shown work that its agent left running, in this office process.
   * It is kept while a turn runs or the pane cannot be read, and ends when an idle pane shows none: the grace such
   * work is given counts from here and from nothing else (`backgroundGraceMs`).
   */
  readonly backgroundSince?: number;
  /**
   * When a rebuild of this employee's laptop was last issued while an agent ran in it, or may have. Written by the
   * driver, which keeps an office-wide limit by it (`EmployeeSupervisor`), and kept across office restarts for a day.
   */
  readonly occupiedRebuildAt?: number;
  readonly attempts: Readonly<Partial<Record<SupervisorAction, SupervisorAttempt>>>;
  /** Times of this employee's automatic rebuilds within the last day. */
  readonly rebuilds: readonly number[];
  readonly lastAction?: {
    readonly action: SupervisorAction;
    readonly at: number;
    readonly outcome: SupervisorOutcome;
    readonly detail?: string;
    /** A rebuild of a laptop that was stopped from outside: it is not added to `rebuilds` when it is done. */
    readonly uncounted?: true;
  };
}

/**
 * How an action ended. `issued` is what is recorded before the effect, so a crash in the middle still spent the
 * attempt. `busy` means another operation held the employee and nothing was tried: that attempt is given back.
 */
export type SupervisorOutcome = 'issued' | 'done' | 'refused' | 'failed' | 'busy';

export const EMPTY_SUPERVISOR_HISTORY: SupervisorHistory = Object.freeze({
  fingerprint: '',
  since: 0,
  attempts: Object.freeze({}),
  rebuilds: Object.freeze([]),
});

/** A history-free reading of one observation. */
export interface SupervisorClassification {
  readonly condition: SupervisorCondition;
  readonly sentence: string;
  /** The raw code or error class the condition was read from, for tooltips and logs. */
  readonly code?: string;
  /** Stable detail of the problem. Empty for conditions that are not problems. */
  readonly fingerprint: string;
  /** What only a person can do about it, when the classification alone already says so. */
  readonly needsHuman?: string;
}

export interface SupervisorNextStep {
  /** The action to take, or null when there is nothing to do right now. */
  readonly action: SupervisorAction | null;
  /** Earliest time the action may run (or the next rung is considered). */
  readonly at?: number;
  /** Why nothing is happening yet, in plain words. */
  readonly waitingFor?: string;
  /** What the driver must re-prove immediately before running the action. */
  readonly preconditions: readonly SupervisorPrecondition[];
  /**
   * The rebuild replaces a laptop that was stopped from outside together with its storage holder, as after a host
   * restart. It is not counted against the limit of rebuilds per day (`issueSupervisorAttempt`).
   */
  readonly uncounted?: true;
}

export interface SupervisorAssessment {
  readonly condition: SupervisorCondition;
  readonly sentence: string;
  readonly code?: string;
  readonly fingerprint: string;
  readonly next: SupervisorNextStep;
  /** What a person or a managing agent has to do, when the supervisor will not or cannot. */
  readonly needsHuman?: string;
}

// ─── Codes ────────────────────────────────────────────────────────────────────

/**
 * How a recognized laptop code is handled:
 * - `wait`: a read that raced or an operation still running; observe again. One that never ends is treated as a
 *   laptop that never finished starting.
 * - `retry`: the same request sent again is the documented next step. A laptop nothing runs in is rebuilt if that
 *   never helps; one whose agent runs and can be reached is kept (`rebuildGate`).
 * - `rebuild`: the operation cannot advance; a fresh laptop is the reset. Only this kind is a reason to rebuild a
 *   laptop whose agent runs and can be reached, and then between that agent's turns.
 * - `stopped`: the laptop container is not running. A stopped laptop is rebuilt. When no other laptop of the box
 *   is running either, the host most likely restarted: the office recovers the shared pool first, by itself, and
 *   the rebuild waits for that (`rebuildGate`).
 * - `retry-owner`: re-send while the operation offers it; otherwise the cause is outside one laptop and the office
 *   works on it there (the shared pool, the stored home), or says what only a person can change.
 * - `provider`: the laptop runs but no agent of this employee is confirmed in it. The agent is started again in
 *   place where the office can do that; a laptop a read shows to be empty is rebuilt.
 * - `viewer`: the agent may be fine; the office terminal is not attached.
 * - `owner`: recognized, and once left to the owner. Each now has its own way forward (`classifyOwnerCode`); a
 *   plan move that is held by one is still not abandoned for it.
 */
export type SupervisorCodeKind =
  | 'wait'
  | 'retry'
  | 'rebuild'
  | 'stopped'
  | 'retry-owner'
  | 'provider'
  | 'viewer'
  | 'owner';

const CODES: Readonly<Record<string, readonly [SupervisorCodeKind, string]>> = {
  DOCKER_CONTINUATION_BUSY: ['wait', 'Another laptop operation for {name} is running right now.'],
  DOCKER_REPROVISION_BUSY: ['wait', 'Another laptop operation for {name} is running right now.'],
  DOCKER_CONTINUATION_ORIGINAL_ATTEMPT_PENDING: ['wait', "{name}'s laptop set-up has not finished yet."],
  DOCKER_CONTINUATION_DESTINATION_CHANGED_DURING_READ: ['wait', "{name}'s laptop changed while it was being read."],
  DOCKER_CONTINUATION_UNCONFIRMED: ['wait', "The office could not read {name}'s laptop just now."],
  DOCKER_CONTINUATION_EXISTING_PROVIDER_UNCONFIRMED: [
    'wait',
    "The office could not verify the agent process in {name}'s laptop.",
  ],
  DOCKER_CONTINUATION_TARGET_CHANGED: ['wait', "{name}'s record changed while their laptop was being read."],
  DOCKER_CONTINUATION_ORIGINAL_CHANGED: ['wait', "{name}'s laptop record changed while it was being read."],
  DOCKER_CONTINUATION_PROVIDER_VIEW_CHANGED: ['wait', "{name}'s agent changed while it was being read."],
  DOCKER_CONTINUATION_PROVIDER_HEALTH_CHANGED: ['wait', "{name}'s agent changed while it was being read."],
  DOCKER_CONTINUATION_OFFICE_CHANGED: ['wait', "{name}'s attendance changed while their laptop was being set up."],
  DOCKER_CONTINUATION_OFFICE_UNCONFIRMED: ['wait', "{name}'s return to the office is not recorded yet."],
  // Reads of the laptops' processes that a busy box can fail. Each read is repeated; one that never succeeds is
  // reported as stalled, like any other wait.
  DOCKER_RESOURCE_PROBE_DEADLINE: [
    'wait',
    "The office could not finish reading {name}'s laptop in time; the box is busy.",
  ],
  DOCKER_RESOURCE_INIT_UNKNOWN: ['wait', 'The office could not read the first process of a laptop just now.'],
  DOCKER_RESOURCE_INIT_CHANGED: ['wait', "A laptop's first process changed while the office was reading it."],
  // More results of those reads that say nothing about any one laptop: something moved while it was read, or a
  // container was between two states. Unlisted, each would count as a code the office does not know.
  DOCKER_RESOURCE_OBSERVATION_CHANGED: ['wait', "A laptop's processes changed while the office was reading them."],
  DOCKER_RESOURCE_MEMBERS_CHANGED: ['wait', 'A laptop started or stopped while the shared pool was being read.'],
  DOCKER_RESOURCE_MEMBERS_UNKNOWN: ['wait', 'The office could not read which laptops are in the shared pool just now.'],
  DOCKER_RESOURCE_LEAF_CENSUS_CHANGED: [
    'wait',
    'The limits helpers of the shared pool changed while the office was reading them.',
  ],
  DOCKER_RESOURCE_CONTAINER_UNKNOWN: ['wait', 'A laptop was between two states while the office was reading it.'],
  DOCKER_RESOURCE_PROBE_PROCESS_EXITED: ['wait', "A process ended while the office was reading a laptop's processes."],
  DOCKER_CONTINUATION_CONTAINER_STATE_UNKNOWN: [
    'wait',
    "{name}'s laptop container was between two states while the office was reading it.",
  ],
  DOCKER_CONTINUATION_DESTINATION_STATE_UNKNOWN: [
    'wait',
    "{name}'s laptop container reported a state the office could not read just now.",
  ],

  DOCKER_RESOURCE_HELPER_RETRY_PENDING: [
    'retry',
    "Setting the resource limits of {name}'s laptop was interrupted by a process that ended. That is harmless.",
  ],
  DOCKER_RESOURCE_HELPER_RETRY_EXHAUSTED: [
    'retry',
    "Setting the resource limits of {name}'s laptop failed three times in a row on a busy box.",
  ],
  DOCKER_RESOURCE_HELPER_RETRY_UNCONFIRMED: [
    'retry',
    "The office could not confirm that an earlier attempt to set {name}'s laptop limits has stopped.",
  ],
  DOCKER_EPHEMERAL_PREPARATION_REQUIRED: ['retry', "{name}'s laptop scratch space still has to be prepared."],
  // What a laptop set-up answers when it meets the stopped anchor of the shared pool, as after a host restart. A
  // set-up never starts a stopped anchor: the office's pool step does, and the same request then goes on.
  DOCKER_RESOURCE_ANCHOR_START_UNCONFIRMED: [
    'retry',
    "The anchor of the shared pool is stopped, so {name}'s laptop set-up could not go on. The office recovers the pool first.",
  ],
  DOCKER_CONTINUATION_EFFECT_UNCONFIRMED: [
    'retry',
    "A step of {name}'s laptop set-up did not confirm that it finished.",
  ],

  DOCKER_RESOURCE_HELPER_FAILED: ['rebuild', "The helper that sets {name}'s laptop limits failed."],
  DOCKER_RESOURCE_WORKER_HELPER_UNACKNOWLEDGED: [
    'rebuild',
    "The helper that sets {name}'s laptop limits never confirmed them.",
  ],
  DOCKER_RESOURCE_HELPER_ATTEMPTS_SPENT: [
    'rebuild',
    "Setting the resource limits of {name}'s laptop failed as often as the office tries for one laptop.",
  ],
  DOCKER_RESOURCE_HELPER_REFUSED: ['rebuild', "The helper refused to set {name}'s laptop limits."],
  DOCKER_RESOURCE_HELPER_CLOSE_UNCONFIRMED: [
    'rebuild',
    "The helper could not confirm it released {name}'s laptop control files.",
  ],
  DOCKER_RESOURCE_HELPER_FAILURE_UNKNOWN: [
    'rebuild',
    "The helper that sets {name}'s laptop limits stopped without a reason the office recognizes.",
  ],
  DOCKER_RESOURCE_HELPER_RETRY_SCOPE_CHANGED: [
    'rebuild',
    "{name}'s laptop or its approved limits changed after the limits step failed.",
  ],
  // Both are put right in place while the laptop runs, when the read offers that; a rebuild follows only if that
  // never helps, and where an agent runs there, only between its turns.
  DOCKER_CONTINUATION_RESOURCES_UNCONFIRMED: ['rebuild', "{name}'s laptop does not show its approved resource limits."],
  DOCKER_RESOURCE_LEAF_ACK_MISSING: [
    'rebuild',
    "Nothing on record confirms the approved resource limits of {name}'s laptop any more.",
  ],
  DOCKER_CONTINUATION_START_UNCONFIRMED: ['rebuild', "{name}'s laptop was asked to start and is not running."],
  // Nothing runs in such a laptop; the new one is made without the GPU (see `gpuRefusedLaptop`).
  DOCKER_CONTINUATION_GPU_UNAVAILABLE: [
    'rebuild',
    "The container engine could not give {name}'s laptop the GPU, so it did not start. The office makes it again without the GPU.",
  ],
  DOCKER_CONTINUATION_DESTINATION_UNCONFIRMED: ['rebuild', "{name}'s laptop container cannot be found."],
  // A create or a start recorded as issued that left nothing behind: the request sent again issues it again.
  DOCKER_CONTINUATION_DESTINATION_NOT_CREATED: [
    'retry',
    "{name}'s new laptop was asked for and not made yet; the office asks for it again.",
  ],
  DOCKER_CONTINUATION_START_NOT_ISSUED: [
    'retry',
    "{name}'s new laptop was made and never started; the office starts it again.",
  ],
  DOCKER_CONTINUATION_DESTINATION_NOT_STOPPED: [
    'rebuild',
    "{name}'s new laptop was already running before the office started it.",
  ],
  DOCKER_CONTINUATION_DESTINATION_CHANGED: ['rebuild', "{name}'s laptop is not the container the office recorded."],
  DOCKER_CONTINUATION_CONTAINER_STOPPED: ['stopped', "{name}'s laptop container has stopped."],
  DOCKER_CONTINUATION_DESTINATION_STOPPED: ['stopped', "{name}'s laptop container has stopped."],
  DOCKER_CONTINUATION_IDENTITY_UNCONFIRMED: ['rebuild', "{name}'s laptop does not hold its office credential."],
  DOCKER_CONTINUATION_POLICY_CHANGED: [
    'rebuild',
    "{name}'s approved resource limits changed after their laptop set-up began.",
  ],
  DOCKER_CONTINUATION_WORKER_IMAGE_CHANGED: [
    'rebuild',
    "{name}'s laptop was built from an image this office no longer uses.",
  ],
  // Read from the unused source of an employee who has no laptop record; see `classifyLaptop`.
  DOCKER_CONTINUATION_SOURCE_IMAGE_OUTDATED: [
    'rebuild',
    "{name}'s laptop has never been started and was made for an earlier laptop image, so the office cannot start it.",
  ],

  // The pool's approved limits are written again in place when the read offers that. No laptop is rebuilt for it.
  DOCKER_CONTINUATION_POOL_UNCONFIRMED: [
    'retry-owner',
    'The shared resource pool that all laptops use is not confirmed.',
  ],
  DOCKER_RESOURCE_POOL_HELPER_UNACKNOWLEDGED: [
    'retry-owner',
    'Nothing on record confirms the limits of the shared resource pool.',
  ],
  // The small container that holds the laptop's home and Nix directories open is not running, as after a host
  // restart, and nothing starts it again. A fresh laptop gets a new one.
  DOCKER_CONTINUATION_STORAGE_UNCONFIRMED: [
    'rebuild',
    "The container that holds {name}'s home storage for their laptop is not running, so the laptop cannot be confirmed.",
  ],
  DOCKER_RESOURCE_LEAF_WRITER_IMAGE_UNAVAILABLE: [
    'retry-owner',
    'The office is configured with a limits helper image that the container engine does not have.',
  ],
  // The office has no laptop image in which an agent can run: its own was built without the worker tools and no
  // earlier one that worked is left (docker-laptop-image-selection.ts). A rebuild would make an unusable laptop, so
  // none is issued; the step is asked again, and it goes through once a usable image is on the host. While an
  // earlier image is left the office uses that one, and a laptop of the unusable image is one "of an image this
  // office no longer uses", which is rebuilt.
  DOCKER_CONTINUATION_WORKER_TOOLS_MISSING: [
    'retry-owner',
    'The office has no laptop image in which an agent can run, so it cannot make {name} a laptop: the image it is configured with was built without the worker tools, and no earlier laptop image that worked is left on this host.',
  ],
  DOCKER_CONTINUATION_WORKER_IMAGE_UNCONFIRMED: [
    'retry',
    'The office could not read its laptop image from the container engine just now.',
  ],

  DOCKER_CONTINUATION_PROVIDER_UNCONFIRMED: ['provider', "No running agent is confirmed in {name}'s laptop."],
  DOCKER_CONTINUATION_EXISTING_VIEW_UNCONFIRMED: [
    'viewer',
    "The office terminal could not be connected to {name}'s laptop.",
  ],

  DOCKER_CONTINUATION_OWNER_POLICY_REQUIRED: ['owner', "{name}'s laptop has no approved resource limits."],
  DOCKER_CONTINUATION_FOREIGN_PROVIDER: [
    'owner',
    "Something the office did not start is running in {name}'s laptop terminal.",
  ],
  DOCKER_CONTINUATION_RUNTIME_CHANGED: ['owner', "The office's laptop configuration changed while it was running."],
};
/** Holds whose cause is the pool that every laptop shares. Rebuilding one laptop never settles them. */
const SHARED_POOL_CODES: ReadonlySet<string> = new Set([
  'DOCKER_CONTINUATION_POOL_UNCONFIRMED',
  'DOCKER_RESOURCE_POOL_HELPER_UNACKNOWLEDGED',
]);
/** What a laptop read offers that the supervisor's re-send performs. */
const RESENDABLE: readonly string[] = ['continue', 'retry', 'repair', 'repair-pool'];
/** Codes that say a fresh laptop is the reset. A re-send refused with one of them has nothing left to re-send. */
const FRESH_LAPTOP_KINDS: readonly (SupervisorCodeKind | undefined)[] = ['rebuild', 'stopped'];
export function sharedPoolCode(code: string | undefined): boolean {
  return code !== undefined && SHARED_POOL_CODES.has(code);
}
const REPAIR_POOL_BY_HAND =
  'The office puts the approved limits of the shared pool back itself and tries again about every ten minutes. ' +
  'The same by hand: GET …/docker-pool/status, then POST …/docker-pool/repair ' +
  '(or …/docker-pool/reconcile when the status offers that instead). No laptop is stopped.';
/** Shown while a rebuild or a start waits for the pool that the office is recovering after a host restart. */
const POOL_WAIT = 'the shared pool, which the office is recovering after a host restart';
const POOL_READ_WAIT = 'a read of the shared pool, which the office could not make yet';
/** Why the office could not start a stopped pool, by the code the pool service refused with. */
const POOL_STUCK: Readonly<Record<string, string>> = {
  DOCKER_POOL_COLD_WORKERS_RUNNING:
    "A laptop container of this office is running, paused or restarting although the pool's anchor is stopped, and " +
    'the pool is never started beside one. The office starts the pool by itself once no container with the laptop ' +
    'label of this office runs.',
  DOCKER_POOL_COLD_WRITER_UNCONFIRMED:
    "A helper container that writes the pool's limits is still running, or is of an image this office is not " +
    'configured with, so the office cannot prove that it writes nothing more. The office starts the pool by itself ' +
    'once every such helper has ended. One of an image it does not know has to be removed by the owner.',
  DOCKER_POOL_COLD_ANCHOR_DEAD:
    "The container engine reports the pool's anchor container as dead: it failed to remove or stop it, and such " +
    'a container can be neither started nor used again. The office removes it itself while nothing of this office ' +
    'runs, and the next laptop set-up creates the pool again.',
  DOCKER_POOL_COLD_ANCHOR_NOT_STOPPED:
    "The pool's anchor container is neither running nor stopped: it is paused or restarting. The office starts it " +
    'by itself once the container engine reports it stopped.',
  DOCKER_POOL_COLD_POLICY_CHANGED:
    'The employees of this office are approved with different limits for the shared pool, and no record says ' +
    'which approval is the newer one, so the office does not choose between them. Approve the same pool limits ' +
    'for every employee and the office starts the pool at its next look.',
  DOCKER_POOL_COLD_ATTEMPT_HELD:
    'A recovery of the pool was started and did not finish, and the office cannot yet prove how its helper ended. ' +
    'It finishes that recovery as itself and starts no second one beside it.',
  DOCKER_POOL_COLD_SOURCE_CHANGED:
    'What the office found changed between its look and its step. It looks again and steps on what it finds then.',
};
const ANCHOR_DEAD_CODE = 'DOCKER_POOL_COLD_ANCHOR_DEAD';
const POOL_REMOVAL_OFF =
  "The container engine reports the pool's anchor container as dead, so it can be neither started nor used " +
  'again. Removing it is a repair, and the company setting supervisorAutoRepair is off, so the office does not ' +
  'take that step. Switch supervisorAutoRepair on (PUT /api/company/settings), or remove it yourself: ' +
  'POST /api/company/employees/:id/docker-pool/remove-dead-anchor.';
const POOL_REPAIR_OFF =
  'Starting the stopped anchor is a repair, and the company setting supervisorAutoRepair is off, so the office ' +
  'does not take that step. Switch supervisorAutoRepair on (PUT /api/company/settings), or recover the pool ' +
  'yourself: GET /api/company/employees/:id/docker-pool/cold-preview, then POST the same path with cold-recover.';

/** What is said once a pool has stayed stopped for `poolStuckMs`: why, by code, and what the office does next. */
function poolStuck(detail: NonNullable<SupervisorObservation['laptop']['poolDetail']>): string {
  // The removal of a dead anchor is refused by the container engine, if at all, and in its own words.
  const removal = detail.step === 'remove-dead-anchor';
  const code = removal ? detail.code : (detail.refused ?? detail.code);
  const reason = detail.repairOff
    ? removal
      ? POOL_REMOVAL_OFF
      : POOL_REPAIR_OFF
    : removal && detail.refused
      ? `${POOL_STUCK[ANCHOR_DEAD_CODE]} Its last attempt did not remove it: ${detail.refused}.`
      : ((code && POOL_STUCK[code]) ??
        (code ? `The pool service refused to start it (${code}).` : 'The office has not been able to start it.'));
  const next = detail.step
    ? ` and takes its next step (${detail.step})${detail.stepAt === undefined ? '' : ' at ' + when(detail.stepAt)}`
    : '';
  return (
    `The shared pool of this office has been stopped since ${when(detail.since)}, and no laptop can be set up ` +
    `without it. ${reason}${code && !detail.repairOff && POOL_STUCK[code] ? ` (${code})` : ''} The office looks at ` +
    `the pool again every minute${next}, and brings this employee back by itself once the pool runs.`
  );
}

/**
 * The wait for the shared pool, when it holds this employee back. A pool that is known to be stopped always does,
 * and once it has stayed stopped for `poolStuckMs` the report says why instead of only that it waits. With
 * `unread`, a pool the office could not read holds back as well, for `poolUnreadGraceMs` and no longer.
 */
function poolWait(
  observed: SupervisorObservation,
  now: number,
  policy: SupervisorPolicy,
  unread = false
): Gate | undefined {
  if (observed.laptop.poolAlive === true) return undefined;
  const pool = observed.laptop.pool,
    detail = observed.laptop.poolDetail;
  if (pool === 'unknown' && unread) {
    const until = (detail?.since ?? now) + policy.poolUnreadGraceMs;
    return now < until ? { kind: 'wait', waitingFor: POOL_READ_WAIT, at: until } : undefined;
  }
  if (pool !== 'down') return undefined;
  return detail && now - detail.since >= policy.poolStuckMs
    ? { kind: 'human', needsHuman: poolStuck(detail) }
    : { kind: 'wait', waitingFor: POOL_WAIT };
}
/** A refused local-model launch check: its code carries the reason after this prefix and its message says the rest. */
const LOCAL_MODEL_PREFIX = 'DOCKER_CONTINUATION_LOCAL_MODEL_';

const OWNER_STEPS: Readonly<Record<string, string>> = {
  DOCKER_CONTINUATION_OWNER_POLICY_REQUIRED:
    'Approve the resource limits: PUT /api/company/employees/:id/docker-policy, then continue the laptop.',
  DOCKER_RESOURCE_POOL_HELPER_UNACKNOWLEDGED: REPAIR_POOL_BY_HAND,
  DOCKER_CONTINUATION_POOL_UNCONFIRMED: REPAIR_POOL_BY_HAND,
  DOCKER_RESOURCE_LEAF_WRITER_IMAGE_UNAVAILABLE:
    'Load the configured helper image or correct the office setting, then continue the laptop.',
  DOCKER_CONTINUATION_WORKER_TOOLS_MISSING:
    'Nothing has to be done to any laptop: the office makes none until it has a usable laptop image, and it ' +
    'looks again every minute. It needs an office release whose laptop image carries the worker tools (tmux ' +
    'under /opt/reverie-worker-tools).',
};

export function supervisorCodeKind(code: string): SupervisorCodeKind | undefined {
  if (Object.hasOwn(CODES, code)) return CODES[code]![0];
  return code.startsWith(LOCAL_MODEL_PREFIX) && /^[A-Z_]{1,64}$/.test(code.slice(LOCAL_MODEL_PREFIX.length))
    ? 'retry-owner'
    : undefined;
}

function codeSentence(code: string, name: string, message?: string): string {
  if (Object.hasOwn(CODES, code)) return CODES[code]![1].replaceAll('{name}', name);
  return message ? clip(message, 400) : `${name}'s agent cannot start with its current model settings.`;
}

function clip(text: string, limit: number): string {
  // eslint-disable-next-line no-control-regex
  const clean = text.replace(/[\u0000-\u001f\u007f-\u009f]+/g, ' ').trim();
  return clean.length > limit ? clean.slice(0, limit - 1) + '…' : clean;
}

// ─── Plan moves ───────────────────────────────────────────────────────────────

/**
 * Why a held plan move stopped, read from its recorded error. `unrecognized` is every text this module does not
 * know: such a move is continued as often as any other (the move's own record offers that) and then abandoned.
 * The class decides only how long the office waits before it abandons, never whether it does.
 */
export type SupervisorMoveErrorClass =
  | 'sign-in'
  | 'owner-decision'
  | 'first-run'
  | 'laptop-step'
  | 'wait'
  | 'owner'
  | 'unrecognized';

export function classifyMoveError(error: string | undefined): SupervisorMoveErrorClass {
  const text = (error ?? '').trim();
  if (!text) return 'unrecognized';
  // The three sentences `describeStartupScreen` writes, and the bare composer refusal.
  if (text.includes('The office never answers a sign-in prompt')) return 'sign-in';
  if (text.includes("That choice is the owner's")) return 'owner-decision';
  if (
    text.includes('has not reached its composer yet') ||
    text.includes('which the office could not answer on its own') ||
    text === 'The existing candidate is not at its verified composer'
  )
    return 'first-run';
  // `planMoveTargetWorkingMessage`: the new session is up and its agent was working; that turn only has to end.
  if (text.includes('is up and working on a turn')) return 'wait';
  if (/^DOCKER_[A-Z0-9_]{1,96}$/.test(text)) {
    const kind = supervisorCodeKind(text);
    if (kind === 'retry' || kind === 'rebuild' || kind === 'stopped' || kind === 'provider') return 'laptop-step';
    if (kind === 'wait' || kind === 'viewer') return 'wait';
    if (kind === 'owner' || kind === 'retry-owner') return 'owner';
  }
  return 'unrecognized';
}

const ACTIVE_MOVE_PHASES = new Set(['waiting', 'creating', 'starting', 'checking', 'stopping']);

/**
 * How long a held move is kept for a cause that lies outside the move, before it is abandoned like any other.
 *
 * Two causes are outside: an operation that only has to finish (`wait`), and something every laptop shares
 * (`owner`: the pool's limits, the office's own configuration). Continuing such a move again finds the same
 * thing, and the office repairs each of them by another path, so the move is given thirty minutes from the moment
 * the problem was first seen. That covers the repair of the pool's limits. After it the move is abandoned: the
 * employee is not kept out of work for a move that cannot finish.
 *
 * Every time here is counted from `watchedSince`: the unbroken time for which THIS office process has seen the
 * move held, its own continues included. Time in which the office was not running does not count, and neither does
 * time in which it saw the pool down, which is a problem of its own (`classifyMove`). So a move is never closed at
 * a new process's first look because its time ran out while nothing was looking, or while nothing could work.
 *
 * Only a continue can tell whether such a cause is gone: the laptop of an employee who is being moved is not read,
 * and the office's look at the pool says whether its anchor runs, not whether its limits are confirmed again. So
 * the three continues of a round are spread as probes over that time instead of being spent in its first minutes:
 * one at once, one not before `outsideProbeMs`, and the last not before the thirty minutes are over. The move is
 * abandoned only after that last probe has found the cause still there. A move is therefore never abandoned
 * because all its probes fell inside an outage that then ended. For as long as the cause is outside the move it is
 * one problem, whichever code names it at the moment, so a second code of the same outage does not start the
 * thirty minutes again.
 *
 * A host restart is not one of these and is not given a time, because there the office does see the cause. While
 * its own look finds the pool down (`poolDown`), a move is neither continued nor closed, whatever its error and
 * for as long as that lasts: see `abandonMoveGate`. No probe is spent against a pool that is known to be down;
 * the probes above are for the causes that look does not show. A move that stopped because a laptop's storage
 * holder is not running (`DOCKER_CONTINUATION_STORAGE_UNCONFIRMED`) is a step of the move itself: nothing starts
 * a holder again, so no other repair would let that move go on.
 *
 * A move that stopped at the sign-in screen of its new session is NOT such a cause, whatever the office reports
 * about the plan. That screen is only reached after the move has launched the agent in the candidate laptop, and
 * the candidate keeps the plan's sign-in in a folder of its own. A sign-in made at the office afterwards does not
 * reach that folder, the office places none there for a held move, and a sign-in typed into the candidate changes
 * the account material the move installed, which the move's own check then refuses
 * (`DOCKER_PLAN_ACCOUNT_AUTH_CHANGED`). Waiting for the plan to be signed in could therefore never finish the
 * move. A continue succeeds only when the candidate got past the screen by itself, so such a move is continued and
 * abandoned on the same times as any other; once it is abandoned the employee is an ordinary employee on that plan
 * and the laptop's own sign-in repair applies.
 */
export const SUPERVISOR_MOVE_POLICY: { readonly outsideCauseMs: number; readonly outsideProbeMs: number } = {
  outsideCauseMs: 30 * MINUTE,
  outsideProbeMs: 10 * MINUTE,
};
/** The classes of move error whose cause lies outside the move. */
const OUTSIDE_MOVE_CAUSES: readonly SupervisorMoveErrorClass[] = ['wait', 'owner'];

// ─── Classification ───────────────────────────────────────────────────────────

const classified = (
  condition: SupervisorCondition,
  sentence: string,
  detail: { code?: string; fingerprint?: string; needsHuman?: string } = {}
): SupervisorClassification => ({
  condition,
  sentence,
  ...(detail.code ? { code: detail.code } : {}),
  fingerprint: detail.fingerprint ?? '',
  ...(detail.needsHuman ? { needsHuman: detail.needsHuman } : {}),
});

function plan(observed: SupervisorObservation): string {
  return observed.planLabel ? `the plan “${clip(observed.planLabel, 80)}”` : 'their plan';
}

function classifyMove(observed: SupervisorObservation): SupervisorClassification | undefined {
  const move = observed.move,
    name = observed.name;
  if (!move) return undefined;
  if (move.busy || ACTIVE_MOVE_PHASES.has(move.phase))
    return classified('move-in-progress', `${name} is being moved to another plan.`);
  if (move.phase !== 'recovery-required') return undefined;
  const error = clip(move.error ?? 'no reason was recorded', 300),
    fingerprint = `move:${move.id}:${error}`;
  // Every held move has the same ladder: it is continued while its record offers that, and then closed. None is
  // kept for the owner, so no class of error and no missing step ends in a sentence that asks for one.
  // A held move of the retired runtime gates no laptop, so it is not judged here, in front of the laptop: see
  // `besideTheLaptop`.
  if (!move.docker) return undefined;
  const kind = classifyMoveError(move.error);
  return classified('move-held-retryable', `${name}'s plan move stopped part-way: ${error}`, {
    code: 'move-' + kind,
    // While the office sees the pool down, that is the problem, whatever the move's own error says: the times a
    // move is given are not used up by an outage, and start again when the pool is back. Otherwise a cause outside
    // the move is one problem for as long as it lasts, whichever code names it at the moment.
    fingerprint: poolDown(observed)
      ? `move:${move.id}:pool-down`
      : OUTSIDE_MOVE_CAUSES.includes(kind)
        ? `move:${move.id}:outside`
        : fingerprint,
  });
}

/** What a held laptop move waits for outside itself, in plain words; undefined when its cause is its own. */
function moveCauseOutside(observed: SupervisorObservation): string | undefined {
  const kind = classifyMoveError(observed.move?.error);
  if (kind === 'wait') return 'the operation that holds the move to finish';
  if (kind === 'owner') return 'the repair of what holds the move, which every laptop shares';
  return undefined;
}

/** What a move that is held for its own reasons waits for before it is closed. */
const MOVE_WATCH_WAIT = "the time a held move is given, under this office's eyes, before it is closed";

// Native recovery must observe the same decision for fifteen minutes. Its
// first pane read and its follow-up stop proof happen on a separate schedule.
const TARGET_DECISION_RECOVERY_MS = 20 * MINUTE;
const TARGET_RECOVERY_WAIT = 'the native recovery of the published laptop to finish';

function targetDecisionRecoveryAt(move: NonNullable<SupervisorObservation['move']>, history: SupervisorHistory) {
  return move.targetBound && move.targetDecisionRecovery && classifyMoveError(move.error) === 'owner-decision'
    ? watchedSince(history) + TARGET_DECISION_RECOVERY_MS
    : undefined;
}

/**
 * When the next continue of a move held by a cause outside itself may run: the first at once, the last of the
 * round not before the wait for that cause is over, any other not before `outsideProbeMs`. Each is a probe, and
 * the last one is what the abandon is judged by (`abandonMoveGate`).
 */
function outsideProbeAt(history: SupervisorHistory, policy: SupervisorPolicy): number {
  const count = history.attempts['continue-move']?.count ?? 0,
    watched = watchedSince(history);
  if (count >= policy.ladder['continue-move'].maxAttempts - 1) return watched + SUPERVISOR_MOVE_POLICY.outsideCauseMs;
  return count === 0 ? watched : watched + SUPERVISOR_MOVE_POLICY.outsideProbeMs;
}

/**
 * Continue: only a laptop move, and only while its record offers it. For a move held by a cause outside itself
 * the continues are probes, spread over the wait for that cause (`outsideProbeAt`).
 */
function continueMoveGate(
  observed: SupervisorObservation,
  history: SupervisorHistory,
  now: number,
  policy: SupervisorPolicy
): Gate {
  const move = observed.move;
  // What is left of a closed move is its handoff. It is typed only where the office sees the agent idle; the step
  // itself reads the composer once more and types nothing unless it is empty.
  if (move?.phase === HANDOFF_OWED)
    return observed.session.turn === 'idle' ? { kind: 'ok' } : { kind: 'wait', waitingFor: HANDOFF_WAIT };
  if (!move?.docker || !move.allowedActions.includes('continue-original')) return { kind: 'skip' };
  // A move cannot go on while the anchor of the pool is stopped: its laptops are stopped with it. No continue is
  // spent against that, and the wait has no end of its own (see `abandonMoveGate`).
  const pool = poolWait(observed, now, policy);
  if (pool) return pool;
  if (move.targetRecoveryPending) return { kind: 'wait', waitingFor: TARGET_RECOVERY_WAIT };
  // No continue signs the new session in; the move is closed instead (`targetSignedOut`).
  if (targetSignedOut(observed)) return { kind: 'skip' };
  // A move whose new laptop is up is finished between its agent's turns: see `moveTargetUp`.
  const up = moveTargetUp(observed);
  if (up === 'idle') return { kind: 'ok' };
  if (up) return { kind: 'wait', waitingFor: up === 'working' ? TARGET_TURN_WAIT : TARGET_UNREAD_WAIT };
  const decisionAt = targetDecisionRecoveryAt(move, history);
  if (decisionAt !== undefined && now < decisionAt &&
      (history.attempts['continue-move']?.count ?? 0) >= policy.ladder['continue-move'].maxAttempts - 1)
    return { kind: 'wait', waitingFor: TARGET_RECOVERY_WAIT, at: decisionAt };
  const outside = moveCauseOutside(observed);
  if (!outside) return { kind: 'ok' };
  const at = outsideProbeAt(history, policy);
  return now < at ? { kind: 'wait', waitingFor: outside, at } : { kind: 'ok' };
}

/** What a held move whose new laptop is up waits for before it is continued. */
const TARGET_TURN_WAIT =
  'the end of the turn the agent is working on in its new laptop: the move is finished between its turns';

/** What it waits for while the office terminal in the new laptop does not read the agent's turn. */
const TARGET_UNREAD_WAIT =
  "the office terminal in the new laptop to read its agent's turn again: the move is finished between its turns";

/**
 * Whether the new laptop of a held laptop move is up, and what its agent is doing: `working` or `idle` as the office
 * terminal reads its turn, `unread` while that terminal does not read it, or undefined when the office does not see
 * the new laptop up. Up means the employee is bound to the move's new session (the move published it), no start-up
 * screen is named on it, and nothing says that session or its provider is dead. Without a turn read, as just after
 * an office restart or while the viewer reconnects, the provider's own health read must say it runs.
 *
 * Such a move stopped after its new laptop was running, at one of the reads that finish it: the composer read
 * before the handoff, or a read of the new laptop's processes, which an agent that compiles makes fail by ending
 * processes while they are read. The agent there may already be working on its own. Such a move is never closed
 * (`abandonMoveGate`): closing it leaves the employee in the laptop of a closed move, which the office then
 * rebuilds, discarding what runs there, and the plan move the owner asked for is not finished. One pass whose
 * terminal read could not say is not enough to close it either. It is continued instead, and only while the agent
 * is read idle: the continue reads the new laptop again and types the handoff at an empty composer, so it never lands in
 * the middle of a turn.
 */
function moveTargetUp(observed: SupervisorObservation): 'working' | 'idle' | 'unread' | undefined {
  const move = observed.move,
    session = observed.session;
  if (!move?.docker || move.targetBound !== true || move.phase !== 'recovery-required') return undefined;
  if (session.providerHealth === 'dead' || session.runtimeHealth === 'dead' || session.startupScreen) return undefined;
  // An agent that is not signed in is not up: no continue gets it past that, and the sign-in repair skips an
  // employee whose move is open. Such a move is closed at once (`targetSignedOut`), after which the repair reaches
  // the laptop (Stan, 2026-12-06: held more than two hours at "Login expired").
  if (session.signedOut) return undefined;
  if (session.available && (session.turn === 'working' || session.turn === 'idle')) return session.turn;
  return session.providerHealth === 'healthy' ? 'unread' : undefined;
}

/**
 * A held laptop move published its new session, the employee works there, and the agent there is signed out: its
 * pane says so (`readSignedOutPane`), or it sits at the provider's sign-in screen. The move kept its own copy of the
 * sign-in in the candidate, which no later sign-in at the office reaches, so no continue finishes it, and the
 * laptop's sign-in repair waits for every open move. Such a move is closed at once, without the times a held move
 * is otherwise given and without a continue of this process first: the employee stays on the new session, and the
 * sign-in repair, which keeps the conversation, takes it from there. Otto, 2026-12-19: his move waited more than
 * four hours for the next round of repair steps at "Login expired" while the plan was signed in at the office.
 */
function targetSignedOut(observed: SupervisorObservation): boolean {
  const move = observed.move,
    session = observed.session;
  if (!move?.docker || move.targetBound !== true || move.phase !== 'recovery-required') return false;
  return session.signedOut === true || session.startupScreen?.kind === 'credential';
}

/**
 * This office process has itself continued the move, and that continue came back. For a cause outside the move it
 * must also have been made once the wait for that cause was over. The ladder reaches the abandon only when the
 * outcome of the last continue has been watched, so the move being held now says what that continue found.
 */
function continuedHere(history: SupervisorHistory, after: number): boolean {
  const tried = history.attempts['continue-move'];
  return !!tried?.count && !tried.earlier && tried.lastAt >= after;
}

/**
 * Close the move: abandon a laptop move, or settle one of the retired runtime. Nothing about the error decides
 * whether, only when. What the record offers is not asked here: the service that closes the move decides that
 * itself and refuses in its own words, and a refusal spends one of the rung's few attempts.
 *
 * Three things must hold, and each is about what THIS office process has seen and done:
 *
 * - It has watched the move held, without a break, for the reason's wait (`watchedSince`). Time before the
 *   office started and time in which it saw the pool down do not count.
 * - It has continued the move itself and that continue came back (`continuedHere`). The continues an earlier
 *   process made say nothing about what a restart may have put right. For a cause outside the move the continue
 *   must have been made after the wait was over.
 * - The pool is not seen down.
 *
 * Where this round has no continue left to make, nothing is closed in this round: the next round continues the move
 * first. A move that offers no continue cannot be continued and is closed when the time is over.
 */
function abandonMoveGate(
  observed: SupervisorObservation,
  history: SupervisorHistory,
  now: number,
  policy: SupervisorPolicy
): Gate {
  const move = observed.move;
  // Only a held move can be closed. What a closed move still owes is typed, never given up.
  if (!move || move.phase !== 'recovery-required') return { kind: 'skip' };
  // While the office's own look says the pool is down, as after a host restart, a move is not closed: nothing was
  // tried for it with a pool that works, and closing it would not bring the employee back any sooner, because no
  // laptop can be rebuilt or started either. The outage is a problem of its own (`classifyMove`), so the move's
  // times start again once the pool is back.
  const pool = move.docker ? poolWait(observed, now, policy) : undefined;
  if (pool) return pool;
  if (move.targetRecoveryPending) return { kind: 'wait', waitingFor: TARGET_RECOVERY_WAIT };
  if (targetSignedOut(observed)) return { kind: 'ok' };
  // A move whose new laptop is up is never closed: it is continued between its agent's turns (`moveTargetUp`).
  if (moveTargetUp(observed)) return { kind: 'skip' };
  const outside = move.docker ? moveCauseOutside(observed) : undefined,
    wait = outside ? SUPERVISOR_MOVE_POLICY.outsideCauseMs : policy.ladder['abandon-move'].dwellMs,
    over = Math.max(watchedSince(history) + wait, targetDecisionRecoveryAt(move, history) ?? 0);
  if (now < over) return { kind: 'wait', waitingFor: outside ?? MOVE_WATCH_WAIT, at: over };
  if (!move.docker || !move.allowedActions.includes('continue-original')) return { kind: 'ok' };
  if (continuedHere(history, outside ? over : 0)) return { kind: 'ok' };
  const again = ladderRestartAt(history, policy);
  return {
    kind: 'wait',
    waitingFor: 'the next round of repair steps, which continues the move once more before it may be closed',
    ...(again === undefined ? {} : { at: again }),
  };
}

const POLICY_REQUIRED = 'DOCKER_CONTINUATION_OWNER_POLICY_REQUIRED';
const RUNTIME_CHANGED = 'DOCKER_CONTINUATION_RUNTIME_CHANGED';
const NO_POLICY = 'no-policy';
const NO_LAPTOP = 'no-laptop';
const NOT_BOXED = 'not-boxed';

/**
 * The three codes that were once left to the owner.
 * - No approved limits: the limits step gives the employee the owner's standing default (`SUPERVISOR_LIMITS_PATH`).
 * - Something the office did not start runs in the laptop terminal: the office cannot adopt it, so the laptop is
 *   held until it is rebuilt, between that process's turns like any other laptop an agent runs in.
 * - The office's laptop configuration changed under it: no laptop is at fault and no laptop step helps. The office
 *   restarts itself (`office-self-restart.ts`); for the employee this is a wait, and it is never called stalled.
 */
function classifyOwnerCode(code: string, sentence: string): SupervisorClassification {
  const fingerprint = 'code:' + code;
  if (code === POLICY_REQUIRED) return classified('laptop-not-started', sentence, { code, fingerprint });
  if (code === RUNTIME_CHANGED)
    return classified('starting', `${sentence} The office restarts itself to read it again.`, { code });
  return classified(
    'held-needs-rebuild',
    `${sentence} The office cannot take it over, so the laptop is rebuilt once nothing in it is in the middle of a turn.`,
    { code, fingerprint }
  );
}

function classifyCode(
  observed: SupervisorObservation,
  code: string,
  message?: string,
  providerExit?: string
): SupervisorClassification {
  const name = observed.name,
    kind = supervisorCodeKind(code),
    fingerprint = 'code:' + code;
  // Watched first, then treated as a hold that a rebuild settles: see `unrecognizedCode` and `rebuildGate`.
  if (!kind)
    return classified(
      'held-needs-rebuild',
      `${name}'s laptop reports ${clip(code, 96)}, which the office does not recognize.`,
      { code, fingerprint }
    );
  const sentence = codeSentence(code, name, message);
  if (kind === 'wait') return classified('starting', sentence, { code });
  if (kind === 'viewer') return classified('viewer-lost', sentence, { code, fingerprint });
  if (kind === 'provider')
    return classified(
      'provider-exited',
      providerExit ? `${name}'s agent is not running in their laptop. ${clip(providerExit, 400)}` : sentence,
      { code, fingerprint }
    );
  if (kind === 'owner') return classifyOwnerCode(code, sentence);
  // What a host restart looks like. Nobody is asked for anything: the office recovers the shared pool itself and
  // the rebuild rung waits for it.
  if (kind === 'stopped' && !poolUsable(observed))
    return classified(
      'held-needs-rebuild',
      `${sentence} No other laptop of this office is running either, so the office recovers the shared pool first.`,
      { code, fingerprint }
    );
  if (kind === 'retry-owner') {
    const offered = observed.laptop.continuation?.allowedActions.some((action) => RESENDABLE.includes(action));
    return offered
      ? classified('held-retryable', sentence, { code, fingerprint })
      : classified('needs-owner', sentence, {
          code,
          fingerprint,
          needsHuman: OWNER_STEPS[code] ?? 'Repair what the sentence names, then continue the laptop.',
        });
  }
  return classified(kind === 'retry' ? 'held-retryable' : 'held-needs-rebuild', sentence, { code, fingerprint });
}

/**
 * The one state the office cannot leave by itself. Every laptop operation it has makes a laptop from the record of
 * an earlier one: that record fixes where the employee's home directory is, and the employee's own office network
 * is made by the host set-up. An employee with neither a laptop nor any record of one has nothing to build from.
 * The office goes on reading, and starts a stopped laptop of this employee as soon as one exists.
 */
const NO_FIRST_LAPTOP =
  'This employee has never had a laptop in this office and was not hired into the laptop runtime, so the office ' +
  'does not know that a new, empty home is theirs: it makes a first laptop only for an employee it hired itself. ' +
  'Create the first laptop once with the host set-up; the office starts it by itself as soon as it exists.';

function classifyLaptop(observed: SupervisorObservation): SupervisorClassification {
  const { laptop, session, name } = observed;
  if (laptop.rebuildPending)
    return classified('held-needs-rebuild', `${name}'s laptop rebuild was started and has not finished.`, {
      code: 'rebuild-pending',
      fingerprint: 'rebuild-pending',
    });
  if (!laptop.record) {
    // The limits step gives them the owner's standing default; see `SUPERVISOR_LIMITS_PATH`.
    if (!laptop.policyApproved)
      return classified('laptop-not-started', `${name} has no laptop and no approved resource limits.`, {
        code: NO_POLICY,
        fingerprint: NO_POLICY,
      });
    if (laptop.source === 'stopped')
      return classified('laptop-not-started', `${name} has a fresh laptop that has not been started yet.`, {
        code: 'source-stopped',
        fingerprint: 'source-stopped',
      });
    // A new hire's first source is made, and replaced when it was made for an outdated image, by the start step.
    if (laptop.firstLaptop)
      return classified('laptop-not-started', `${name} was hired and the office is making their first laptop.`, {
        code: 'first-laptop',
        fingerprint: 'first-laptop',
      });
    // An unused laptop holds nothing, so replacing it loses nothing: the rebuild rung takes it, under the same
    // switch, limits and proofs as every other rebuild. With repairs switched off the owner is told the calls.
    if (laptop.source === 'outdated') return classifyCode(observed, 'DOCKER_CONTINUATION_SOURCE_IMAGE_OUTDATED');
    const missing = `${name} has no laptop record, and the office found no laptop to start from.`;
    // An earlier laptop operation of this employee is on record, and the rebuild makes a laptop from that record.
    if (laptop.templateOnRecord)
      return classified('held-needs-rebuild', missing, { code: NO_LAPTOP, fingerprint: NO_LAPTOP });
    return classified('unknown', missing, { code: NO_LAPTOP, fingerprint: NO_LAPTOP, needsHuman: NO_FIRST_LAPTOP });
  }
  const seen = laptop.continuation;
  if (seen?.state === 'held' && seen.code) return classifyCode(observed, seen.code, seen.message, seen.providerExit);
  if (seen?.state === 'pending') {
    // A step that is issued settles by observation. A step that only waits to be issued needs the request again.
    return seen.allowedActions.includes('continue')
      ? classified('held-retryable', `${name}'s laptop set-up stopped before the step after “${seen.phase}”.`, {
          code: 'pending:' + seen.phase,
          fingerprint: 'pending:' + seen.phase,
        })
      : classified('starting', `${name}'s laptop is being set up (${seen.phase}).`);
  }
  if (laptop.restoration?.state === 'held' && seen?.state !== 'ready')
    return classifyCode(observed, laptop.restoration.code);
  // Without a fresh read, a record whose agent launch was issued counts as published, as it does for the laptop
  // runtime's own attach: an employee whose terminal is attached is not read just to move that record on.
  const ready = seen ? seen.state === 'ready' : ['ready', 'provider-issued'].includes(laptop.record.phase);
  if (!ready) return classified('starting', `${name}'s laptop is being set up (${laptop.record.phase}).`);
  if (session.providerHealth === 'dead')
    return classified('provider-exited', `${name}'s agent has exited inside their laptop.`, {
      code: 'provider-dead',
      fingerprint: 'provider-dead',
    });
  const attached = laptop.restoration?.state === 'attached';
  if (session.available && session.viewerHealth !== 'disconnected' && (attached || !laptop.restoration))
    return withoutGpu(observed) ?? classified('healthy', `${name} is running.`);
  if (laptop.restoration?.state === 'held') {
    const code = laptop.restoration.code;
    // With no read of the laptop made now, the office's last attempt to attach its terminal is all there is.
    if (seen?.state !== 'ready' || supervisorCodeKind(code) === 'viewer') return classifyCode(observed, code);
    // The laptop's own read, made now, says it is ready and its agent runs. The attach report is older and
    // narrower: whatever it says, what is wrong is the terminal, and nothing in it is a reason to touch the laptop.
    return classified(
      'viewer-lost',
      `${name}'s laptop is ready and its agent runs, but the office terminal is not connected to it.`,
      { code: code || 'viewer-disconnected', fingerprint: 'viewer:' + code }
    );
  }
  return classified('viewer-lost', `${name}'s agent is running, but the office terminal is not connected to it.`, {
    code: 'viewer-disconnected',
    fingerprint: 'viewer-disconnected',
  });
}

/** The code of a laptop made without the deployment's GPU that may be given it back now. No fault: nothing escalates for it. */
export const SUPERVISOR_GPU_RETURNED = 'gpu-returned';

/**
 * A running laptop that was made without the deployment's GPU (`continuation.gpu`). No laptop states that it needs
 * the GPU, so this is no fault: the employee is running, and the sentence says without what and until when. Once
 * the GPU may be tried again (`returnDue`), the laptop is rebuilt with it between its agent's turns
 * (`gpuReturnGate`). Undefined for every other laptop.
 */
function withoutGpu(observed: SupervisorObservation): SupervisorClassification | undefined {
  const gpu = observed.laptop.continuation?.gpu;
  if (!gpu?.withheld) return undefined;
  const why = gpu.reason ?? 'the container engine could not attach it';
  if (gpu.returnDue)
    return classified(
      'held-needs-rebuild',
      `${observed.name}'s laptop runs without the GPU (${why}). The GPU may be attached again, so the laptop is ` +
        "rebuilt with it once the agent's current turn has ended.",
      { code: SUPERVISOR_GPU_RETURNED, fingerprint: SUPERVISOR_GPU_RETURNED }
    );
  const again = gpu.retryAt ? ` at ${when(gpu.retryAt)}` : ' later';
  return classified(
    'healthy',
    `${observed.name} is running, without the GPU: ${why}. The office tries the GPU again${again}.`
  );
}

/**
 * The rebuild that gives a laptop the GPU back. It is the rule of every laptop an agent may run in, by the same
 * reading of the pane (`paneQuiet`, proved again by the step as `agent-between-turns`), with two differences,
 * because nothing is wrong with such a laptop: it is never rebuilt while the office cannot read the pane, and work
 * the agent left running is waited for however long it runs. The step also takes the office's one try of the GPU
 * at a time (`gpu-returned`), and the rebuild counts against the limit per day.
 */
function gpuReturnGate(
  observed: SupervisorObservation,
  history: SupervisorHistory,
  now: number,
  policy: SupervisorPolicy
): Gate {
  const limit = rebuildLimit(observed, history, now, policy, REBUILD_RUNNING_BY_HAND);
  if (limit) return limit;
  const provider = observed.laptop.provider;
  if (provider === undefined) return { kind: 'ok', preconditions: ['no-agent-running'] };
  if (provider !== 'running' && provider !== 'unknown') return { kind: 'ok', preconditions: ['gpu-returned'] };
  if (!paneQuiet(observed.session, now, policy))
    return { kind: 'wait', waitingFor: HELD_INPUT_WAIT[observed.session.turn ?? 'unknown'] };
  if (observed.session.background === true || mayHoldOtherWork(observed))
    return { kind: 'wait', waitingFor: HELD_INPUT_BACKGROUND_WAIT };
  return { kind: 'ok', preconditions: ['agent-between-turns', 'gpu-returned'] };
}

/**
 * What one observation is rolled into the history as: its classification, and what it says of work left running
 * in the laptop. Two readings say something about that. An idle pane shows whether its agent left work running;
 * any other pane says nothing. The read made inside the laptop says whether anything else of the employee runs
 * there (`laptop.otherWork`): `true` is work left running whatever the pane shows, `false` agrees with a pane
 * that shows none. `unknown`, a read that could not say, counts as work that may be running (`mayHoldOtherWork`):
 * it starts that clock and keeps it, so that a laptop is never rebuilt at once because the office could not look.
 * The clock gives such a laptop the same grace as work that was seen, and then the rebuild follows.
 */
export function sightEmployee(
  observed: SupervisorObservation
): SupervisorClassification & { readonly background?: boolean } {
  const { turn, background } = observed.session;
  const left =
    mayHoldOtherWork(observed) || (turn === 'idle' && background === true) ? true : turn === 'idle' ? false : undefined;
  return { ...classifyEmployee(observed), ...(left === undefined ? {} : { background: left }) };
}

/**
 * The read made inside the laptop found work besides the agent, or could not say whether there is any. Absent,
 * where no such read is made, says nothing.
 */
export function mayHoldOtherWork(observed: {
  readonly laptop: Pick<SupervisorObservation['laptop'], 'otherWork'>;
}): boolean {
  const other = observed.laptop.otherWork;
  return other === true || other === 'unknown';
}

/** Waits that say an operation of the office's own is running or pending. They are no failure to read a laptop. */
const OPERATION_WAITS: ReadonlySet<string> = new Set([
  'DOCKER_CONTINUATION_BUSY',
  'DOCKER_REPROVISION_BUSY',
  'DOCKER_CONTINUATION_ORIGINAL_ATTEMPT_PENDING',
  'DOCKER_CONTINUATION_OFFICE_CHANGED',
  'DOCKER_CONTINUATION_OFFICE_UNCONFIRMED',
  RUNTIME_CHANGED,
]);

/**
 * What one employee's laptop says about whether the OFFICE can read its laptops. The driver adds these up across
 * the office (`EmployeeSupervisor`): an office that reads none of several laptops that run takes the fault for its
 * own and asks for its own restart. That is a strong step, so only one thing counts as evidence for it: the
 * container engine reports the laptop RUNNING, and the office nevertheless cannot attach to it or read it. An
 * employee who is merely held, for whatever reason, says nothing about the office.
 *
 * `running` is the driver's fact that the engine reported this employee's laptop running a moment ago (a read
 * that found an agent in it). A laptop whose own read says ready is running by that read.
 *
 * | The employee                                                          | counts as                         |
 * | --------------------------------------------------------------------- | --------------------------------- |
 * | stopped by the owner, or out of the office                            | nothing: not in the office        |
 * | terminal attached, or the office reads the agent's pane (healthy, an  | `reads`                           |
 * |   agent at a start-up screen, a held laptop with an attached pane)    |                                   |
 * | plan move open, held or running; being moved to another session       | nothing: the move owns the laptop |
 * |   (not the handoff a closed move owes, nor a retired runtime's move)  |   (`moveOwnsLaptop`)              |
 * | a set-up step, another laptop operation, an owner stop or recovery,   | nothing: an operation of the      |
 * |   a start or stop of the session, or an unconfirmed save is running   |   office's own holds them         |
 * | rebuild recorded and not finished                                     | nothing: being rebuilt            |
 * | the shared pool is down, being recovered, or cannot be read           | nothing: waits for the pool       |
 * | session not in a laptop; no laptop record; fresh laptop not started   | nothing: no laptop that runs      |
 * | terminal input held by the office                                     | nothing: every attach is refused  |
 * |                                                                       |   by the office's own hold        |
 * | own read says ready, and no terminal is attached                      | `cannot-read`: it runs, and the   |
 * |                                                                       |   office cannot attach to it      |
 * | own read failed (a wait that is a result of reading, not of an        | `cannot-read` when the engine     |
 * |   operation), e.g. could not be read just now, timed out              |   says it runs; nothing otherwise |
 * | laptop stopped or its container not found                             | nothing: it does not run          |
 * | laptop being set up, or its set-up not finished                       | nothing: being built or started   |
 * | laptop held in the middle of its set-up (limits, identity, image)     | nothing: such a laptop never had  |
 * |                                                                       |   a terminal                      |
 * | agent exited or not confirmed                                         | nothing: there is no agent to read|
 * | the wait for the office's own restart                                 | nothing: already being settled    |
 */
export function officeReading(
  observed: SupervisorObservation,
  running: boolean
): 'reads' | 'cannot-read' | 'no-evidence' {
  const { session, laptop } = observed;
  if (observed.onVacation || observed.desiredRunning !== true) return 'no-evidence';
  const attached =
    laptop.restoration?.state === 'attached' && session.available && session.viewerHealth !== 'disconnected';
  if (session.turn === 'working' || session.turn === 'idle' || attached) return 'reads';
  if (moveOwnsLaptop(observed.move) || observed.bindingMigration || observed.busy || !observed.boxed)
    return 'no-evidence';
  if (!laptop.record || laptop.rebuildPending || session.inputHeld === true) return 'no-evidence';
  if (laptop.pool !== undefined && laptop.pool !== 'up') return 'no-evidence';
  const seen = laptop.continuation;
  if (seen?.state === 'ready') return 'cannot-read';
  const failed =
    seen?.state === 'held' &&
    !!seen.code &&
    supervisorCodeKind(seen.code) === 'wait' &&
    !OPERATION_WAITS.has(seen.code);
  return failed && running ? 'cannot-read' : 'no-evidence';
}

/** One observation, one condition. Reads no history and no clock. */
export function classifyEmployee(observed: SupervisorObservation): SupervisorClassification {
  return besideTheLaptop(observed, classifyAlone(observed));
}

/**
 * What a plan move left on record that gates no laptop. It is looked at only while everything else about the
 * employee is in order: a laptop that needs a repair gets that repair first, by its own ladder and on its own
 * clocks, and the record waits. Its own time is counted while it is what the office sees.
 *
 * A held move of the retired runtime is such a record. It keeps its employee locked against later plan moves and
 * nothing else, so closing it is never worth a minute of a laptop that is down.
 */
function besideTheLaptop(observed: SupervisorObservation, base: SupervisorClassification): SupervisorClassification {
  const move = observed.move;
  if (!move || base.condition === 'owner-stopped') return base;
  if (move.phase === HANDOFF_OWED || move.phase === HANDOFF_UNCONFIRMED) return withHandoff(observed, base);
  if (base.condition !== 'healthy') return base;
  if (move.phase === 'recovery-required' && !move.docker) {
    const error = clip(move.error ?? 'no reason was recorded', 300);
    return classified(
      'move-held-retryable',
      `A plan move of ${observed.name} from before the laptop runtime is still on record as stopped part-way: ${error}`,
      { code: 'move-retired', fingerprint: `move:${move.id}:${error}` }
    );
  }
  return base;
}

/**
 * The phases a closed plan move is shown under while its handoff is not on record as delivered. The move switched
 * the employee to the new session and was closed before it typed there what the agent was to carry on with.
 * `handoff-owed`: the office still types it. `handoff-unconfirmed`: it was typed, or may have been, and nothing
 * confirmed it; it is never typed twice.
 */
const HANDOFF_OWED = 'handoff-owed';
const HANDOFF_UNCONFIRMED = 'handoff-unconfirmed';
const HANDOFF_WAIT = 'the agent to be idle at an empty composer, where the handoff is typed';

/**
 * A plan move owns the employee's laptop: it is open, held or running, and its steps stop, build or start laptops
 * of this employee. Two kinds of record on the move's list own none. What a closed move left owing, its handoff
 * (owed or unconfirmed), is typed into a laptop that is already the employee's, and a held move of the retired
 * runtime gates no laptop at all. Both are looked at beside the laptop (`besideTheLaptop`), so every repair of the
 * laptop goes on under them; without that, an agent parked on a start-up screen beside such a record had no step
 * at all, and the handoff could never be typed either. Every rule that leaves an employee to their move asks this.
 */
export function moveOwnsLaptop(move: SupervisorObservation['move']): boolean {
  if (!move) return false;
  if (move.busy) return true;
  if (move.phase === HANDOFF_OWED || move.phase === HANDOFF_UNCONFIRMED) return false;
  return move.docker || move.phase !== 'recovery-required';
}

/**
 * An employee whose closed move still owes its handoff is never reported as simply running. While the laptop needs
 * a repair, that repair comes first and its sentence says that the handoff is owed as well. Once the employee is
 * otherwise in order, the owed handoff is the problem that is worked on: the continue step types it
 * (`continueMoveGate`). A handoff whose outcome is not known has no step; the sentence goes on saying so.
 */
function withHandoff(observed: SupervisorObservation, base: SupervisorClassification): SupervisorClassification {
  const move = observed.move!,
    name = observed.name;
  if (move.phase === HANDOFF_UNCONFIRMED)
    return {
      ...base,
      sentence:
        `${base.sentence} The handoff of their plan move was typed into the new session, but nothing confirmed that ` +
        'it was submitted. It is never typed twice.',
    };
  if (base.condition !== 'healthy')
    return {
      ...base,
      sentence: `${base.sentence} The handoff of their plan move is still owed; the office types it once the session is ready.`,
    };
  return classified(
    'move-held-retryable',
    `${name} is on the new session, but the handoff of their plan move has not been typed there yet. The office ` +
      'types it once, as soon as the agent is idle at an empty composer.',
    // A problem of its own, with attempts of its own: the continues that were spent on the held move say nothing
    // about typing its handoff (`moveAttemptsAfter` counts by what follows `move:`).
    { code: 'move-handoff-owed', fingerprint: `move:${move.id}+handoff:owed` }
  );
}

/** What the detail of a problem begins with when it is an agent parked on a provider start-up screen. */
const SCREEN_PROBLEM = 'screen:';
/** The code of an agent stopped at the provider's usage-limit menu, short of its composer. */
export const USAGE_LIMIT_SCREEN = 'usage-limit-screen';
/** The code of an agent stopped at a provider question that is the owner's to answer. */
export const OWNER_DECISION_SCREEN = 'owner-decision-screen';

/**
 * The problem a history names is an agent parked on a provider start-up screen, which the office proved by more than
 * the screen's words when it saw it (`readParkedScreen` reports nothing less).
 */
export function parkedScreenProblem(fingerprint: string): boolean {
  return fingerprint.startsWith(SCREEN_PROBLEM);
}

function classifyAlone(observed: SupervisorObservation): SupervisorClassification {
  const name = observed.name;
  if (observed.onVacation || observed.desiredRunning !== true)
    return classified(
      'owner-stopped',
      `${name} is ${observed.onVacation ? 'out of the office' : 'stopped'} by choice.`
    );
  if (observed.bindingMigration) return classified('move-in-progress', `${name} is being moved to another session.`);
  const move = classifyMove(observed);
  if (move) return move;
  const screen = observed.session.startupScreen;
  if (screen) {
    const fingerprint = SCREEN_PROBLEM + screen.label;
    // A sign-in the office puts back and an agent it starts again ask nobody for anything. The one thing it
    // cannot do is sign a plan in that is signed in nowhere, so that alone is said, as soon as it is known.
    if (screen.kind === 'credential')
      return classified('needs-sign-in', `${name} is waiting at ${screen.label}.`, {
        code: observed.planSignedIn === false ? 'plan-signed-out' : 'sign-in-screen',
        fingerprint,
        ...(observed.planSignedIn === false ? { needsHuman: signedOutAtOffice(observed) } : {}),
      });
    if (screen.kind === 'first-run' && screen.answering)
      return classified('waiting-first-run-screen', `${name} is starting: the office is answering ${screen.label}.`);
    // A choice that is the owner's (Claude's question about a conversation from another account). Starting the agent
    // again shows it again, and an Enter would pick its default, which ends the agent: the owner is asked.
    if (screen.kind === 'decision')
      return classified('needs-owner', `${name} is waiting at ${screen.label}. That choice is the owner's.`, {
        code: OWNER_DECISION_SCREEN,
        fingerprint,
        needsHuman: CROSS_ACCOUNT_OWNER_ACTION,
      });
    if (screen.resetAt !== undefined)
      return classified(
        'stuck-first-run-screen',
        `${name} is stopped at ${screen.label}: their plan reached a usage limit, which resets at ${when(screen.resetAt)}. ` +
          'The office never answers that menu, because one of its options buys usage credits.',
        { code: USAGE_LIMIT_SCREEN, fingerprint }
      );
    // No screen is left to the owner. One the office could not answer is cleared by starting the agent again.
    return classified(
      'stuck-first-run-screen',
      `${name} is stuck at ${screen.label}, which the office could not answer.`,
      { code: 'first-run-screen', fingerprint }
    );
  }
  if (!observed.boxed) {
    const { session } = observed;
    if (session.available && session.runtimeHealth !== 'dead' && session.runtimeHealth !== 'disconnected')
      return classified('healthy', `${name} is running.`);
    // No laptop step applies to a session outside a laptop. The office wakes it, as the owner's Wake does.
    return classified(
      'viewer-lost',
      `${name} is not connected. Their session is not in a laptop, so the office wakes it.`,
      {
        code: NOT_BOXED,
        fingerprint: NOT_BOXED,
      }
    );
  }
  const laptop = classifyLaptop(observed);
  if (laptop.condition === 'healthy' && observed.session.signedOut) return signedOutAgent(observed);
  // What decides the repair is said first. The code and the problem's clock stay those of the lost terminal.
  return terminalHeldForGood(observed, laptop.condition)
    ? {
        ...laptop,
        sentence:
          `The office can no longer type into ${name}'s terminal, so the laptop has to be rebuilt once the agent's ` +
          'current turn has ended.',
      }
    : laptop;
}

/** The problem of an agent whose pane says it is signed out (`signedOutAgent`). */
const SIGNED_OUT_PROBLEM = 'signed-out';

/**
 * An agent in a laptop that is otherwise in order, whose idle pane says its sign-in was refused
 * (`readSignedOutPane`). It is never healthy, whatever its provider's health says: the agent runs and takes no turn.
 * It takes the path of a sign-in screen: the plan's sign-in is put into the laptop, and the agent is started again
 * between its turns (`signedOutGate`). Only a plan that is signed in nowhere is said to a person.
 */
function signedOutAgent(observed: SupervisorObservation): SupervisorClassification {
  return classified('needs-sign-in', `${observed.name}'s agent is signed out: its sign-in was refused.`, {
    code: observed.planSignedIn === false ? 'plan-signed-out' : 'signed-out-pane',
    fingerprint: SIGNED_OUT_PROBLEM,
    ...(observed.planSignedIn === false ? { needsHuman: signedOutAtOffice(observed) } : {}),
  });
}

/** What is said while the office itself is signed out of the plan. Information: the office goes on trying. */
function signedOutAtOffice(observed: SupervisorObservation): string {
  return (
    `${plan(observed).replace(/^t/, 'T')} is not signed in at the office. Only the account holder can sign a plan in ` +
    '(Plans); the office never types a sign-in. While this laptop still holds a sign-in that works, the office ' +
    'starts the agent again with it. Otherwise it puts the sign-in into the laptop and starts the agent again once ' +
    'the plan is signed in.'
  );
}

/** What is said once neither the office nor the laptop is known to hold a sign-in of the plan that works. */
function signedOutEverywhere(observed: SupervisorObservation): string {
  return (
    `Neither the office nor this laptop holds a sign-in of ${plan(observed)} that works. Only the account holder ` +
    'can sign a plan in (Plans). The office never types a sign-in; once the plan is signed in, it puts the sign-in ' +
    'into this laptop and starts the agent again by itself.'
  );
}

/**
 * A lost terminal whose input is also held for good. No reconnect gives such a terminal back: the hold is evidence
 * of an input that may have been sent, every attach is refused while it stands, and only a new laptop ends it.
 * A held input beside any other condition changes nothing: that condition keeps its own path and rules.
 */
function terminalHeldForGood(observed: SupervisorObservation, condition: SupervisorCondition): boolean {
  return condition === 'viewer-lost' && observed.boxed && observed.session.inputHeld === true;
}

/** How long an attach the office gave up at its deadline, with no terminal at all, is only nudged. */
export const GIVEN_UP_ATTACH_MS = 30 * MINUTE;

/**
 * The office's attach of this laptop's terminal was given up at its deadline, no terminal exists, and this office has
 * watched that for GIVEN_UP_ATTACH_MS. An attach that hangs (inside a provider set-up, say) refuses every nudge,
 * and chat and every other service wait for that terminal, so it takes the path of a terminal whose input is held:
 * the nudge, then a rebuild under that path's rules (between turns, or once the pane has been unreadable for the
 * blind wait). A lost terminal that exists keeps the plain path.
 */
function attachGivenUp(
  observed: SupervisorObservation,
  base: SupervisorClassification,
  history: SupervisorHistory,
  now: number
): boolean {
  return (
    base.condition === 'viewer-lost' &&
    observed.boxed &&
    !observed.session.available &&
    base.code === 'DOCKER_CONTINUATION_EXISTING_VIEW_UNCONFIRMED' &&
    now - watchedSince(history) >= GIVEN_UP_ATTACH_MS
  );
}

// ─── Ladder ───────────────────────────────────────────────────────────────────

/**
 * The rungs each base condition may climb, in order. A condition that is not listed has no automatic step here;
 * `ladderPath` adds the paths that depend on more than the condition.
 */
export const SUPERVISOR_PATHS: Readonly<Partial<Record<SupervisorCondition, readonly SupervisorAction[]>>> = {
  'viewer-lost': ['reconnect-viewer'],
  'needs-sign-in': ['replace-sign-in', 'relaunch-provider', 'rebuild-laptop'],
  'stuck-first-run-screen': ['relaunch-provider', 'rebuild-laptop'],
  'provider-exited': ['relaunch-provider', 'rebuild-laptop'],
  'held-retryable': ['resend-continuation', 'rebuild-laptop'],
  'held-needs-rebuild': ['resend-continuation', 'rebuild-laptop'],
  'laptop-not-started': ['start-continuation'],
  'move-held-retryable': ['continue-move', 'abandon-move'],
};

/**
 * The path of a lost terminal whose input is also held for good (`terminalHeldForGood`). A lost terminal that
 * still takes input keeps the path above and is never rebuilt for it.
 */
export const SUPERVISOR_HELD_INPUT_PATH: readonly SupervisorAction[] = ['reconnect-viewer', 'rebuild-laptop'];

/**
 * The path of an employee who has no approved resource limits (`no-policy`, or a set-up that reports the same).
 * One step gives them the owner's standing default; the laptop is started from the reading that follows.
 */
export const SUPERVISOR_LIMITS_PATH: readonly SupervisorAction[] = ['apply-standing-limits'];

/**
 * The path of a laptop that has been starting, or between two states, for `stalledAfterMs` without becoming
 * healthy. A wait that does not end is a hold: the recorded request is sent again when the laptop offers that, and
 * the rebuild follows under its usual rules.
 */
export const SUPERVISOR_STALLED_PATH: readonly SupervisorAction[] = ['resend-continuation', 'rebuild-laptop'];

const DAY = 24 * 60 * MINUTE;

type Gate =
  /** `uncounted`: the rebuild this allows is not counted against the limit per day; see `stoppedFromOutside`. */
  | {
      readonly kind: 'ok';
      readonly preconditions?: readonly SupervisorPrecondition[];
      readonly uncounted?: boolean;
    }
  | { readonly kind: 'skip' }
  /** `at`: when the wait ends by itself, where that is known. */
  | { readonly kind: 'wait'; readonly waitingFor: string; readonly at?: number }
  | { readonly kind: 'human'; readonly needsHuman: string };

/** A time as a sentence names it. A sentence built with one stays the same for as long as that time holds. */
function when(at: number): string {
  return new Date(at).toISOString().slice(0, 16).replace('T', ' ') + ' UTC';
}

/** The owner's own switch for the two standing defaults. Naming it is the only refusal the office gives here. */
const STANDING_OFF = 'The standing defaults are switched off (company setting supervisorStandingDefaults).';

/** What is left to a person when the office has nothing approved to build a new hire's first laptop with. */
const FIRST_LAPTOP_BY_HAND =
  'Create the first laptop of this office once with the host set-up; the office starts it by itself, and builds ' +
  'the laptops of later hires from what is approved for it.';

export const REBUILD_EFFECT =
  'A rebuild keeps the home directory and ends the live terminal. Resuming the conversation requires a saved transcript.';
const REBUILD_BY_HAND =
  'Rebuild the laptop: POST /api/company/employees/:id/docker-rebuild/preview, then /apply, then continue it.';
/** The same calls for a laptop whose agent is still running, as it is while only the terminal's input is held. */
const REBUILD_RUNNING_CALLS =
  'POST /api/company/employees/:id/docker-rebuild/preview, then /apply with confirmDiscardRunning (that ends ' +
  'whatever the agent is doing), then continue it.';
const REBUILD_RUNNING_BY_HAND = 'Rebuild the laptop: ' + REBUILD_RUNNING_CALLS;

/**
 * The layout a rebuild uses. An employee's own is the one the owner approved for their most recent laptop
 * operation. One who has none is given the owner's standing default: what every laptop of the office that has a
 * layout shares (`standing.layout`). Two cases are left: the owner switched the standing defaults off, which is
 * named, and an office in which no laptop has a layout at all, so that there is nothing approved to build with.
 */
function layoutGate(observed: SupervisorObservation, byHand: string): Gate | undefined {
  const { templateOnRecord, standing } = observed.laptop;
  if (templateOnRecord || (standing?.enabled && standing.layout)) return undefined;
  if (standing && !standing.enabled)
    return { kind: 'human', needsHuman: `No laptop layout is on record for this employee. ${STANDING_OFF} ${byHand}` };
  return {
    kind: 'human',
    needsHuman:
      'No owner-approved laptop layout is on record for this employee, and no other laptop of this office has one ' +
      `the office could build with. ${byHand}`,
  };
}

/**
 * The two limits every automatic rebuild keeps, whatever its reason. Undefined when both allow one. The limit per
 * day is a pause and not an end: it says when the next rebuild may run, and the ladder goes on from there.
 *
 * `daily: false` leaves the limit per day out. It is for one rebuild only: see `stoppedFromOutside`.
 */
function rebuildLimit(
  observed: SupervisorObservation,
  history: SupervisorHistory,
  now: number,
  policy: SupervisorPolicy,
  byHand: string,
  daily = true
): Gate | undefined {
  const layout = layoutGate(observed, byHand);
  if (layout || !daily) return layout;
  const today = history.rebuilds.filter((at) => now - at < DAY);
  if (today.length < policy.rebuildsPerDay) return undefined;
  const at = today[today.length - policy.rebuildsPerDay]! + DAY;
  return {
    kind: 'wait',
    waitingFor:
      `the daily limit on rebuilds of one laptop (${policy.rebuildsPerDay}): the earlier ones did not hold, and ` +
      `the next one may run at ${when(at)}`,
    at,
  };
}

/** What the office waits for before it rebuilds a laptop an agent may run in, by what the pane shows. */
const HELD_INPUT_WAIT: Readonly<Record<SupervisorTurn, string>> = {
  working: "the agent's current turn to end",
  idle: "the agent's terminal to stay quiet a little longer",
  unknown: "a reading of the agent's terminal",
};

const HELD_INPUT_BACKGROUND_WAIT = 'the work the agent left running to finish';

/** Why a laptop is not rebuilt for a report that the laptop's own read does not bear out. */
const READY_AND_RUNNING =
  "the office's reports of this laptop to agree: the laptop's own read says it is ready and an agent runs in it, " +
  'or nothing the laptop itself reported says it is held, so it is not rebuilt';

/** A laptop code the office does not recognize is what holds this employee. */
function unrecognizedCode(base: Pick<SupervisorClassification, 'code' | 'fingerprint'>): boolean {
  // Read from the fingerprint: a hold that names no code at all is one the office does not recognize either.
  return base.fingerprint.startsWith('code:') && supervisorCodeKind(base.fingerprint.slice(5)) === undefined;
}

const FOREIGN_PROVIDER = 'DOCKER_CONTINUATION_FOREIGN_PROVIDER';

/**
 * What the laptop's own read reports is a reason to rebuild it although its agent runs and the office can reach
 * it: a code the table lists as settled by a rebuild, or something the office did not start in the laptop's
 * terminal. A code the table does not list is not: nothing says a rebuild settles it, and an agent the office can
 * reach is never given up for it (see `rebuildGate`). A code that only the office's attach report carries is none
 * of these.
 */
function rebuildCause(observed: SupervisorObservation): boolean {
  const seen = observed.laptop.continuation,
    code = seen?.state === 'held' ? seen.code : undefined;
  if (!code) return false;
  return supervisorCodeKind(code) === 'rebuild' || code === FOREIGN_PROVIDER;
}

/**
 * The agent can be reached: the office terminal is attached to it, or it reads the agent's pane. An agent the
 * office can reach is not rebuilt for a code it does not know.
 */
function agentReachable(observed: SupervisorObservation): boolean {
  const { session, laptop } = observed;
  const attached =
    laptop.restoration?.state === 'attached' && session.available && session.viewerHealth !== 'disconnected';
  return attached || paneRead(session);
}

/** Why a laptop held for a code the office does not know is kept while its agent can be reached. */
const UNLISTED_REACHABLE =
  "the laptop's own report to clear: it names a code the office does not know, and the agent in it runs and can " +
  'be reached, so nothing is given up for it; the laptop is rebuilt for it only once the agent cannot be reached';

/** The office terminal is attached to the agent's pane and reads it, so the agent can be reached. */
function paneRead(session: SupervisorObservation['session']): boolean {
  return session.turn === 'working' || (session.turn === 'idle' && session.idleSince !== undefined);
}

/** Why a held laptop whose agent can be reached is kept. */
const REACHABLE_AGENT =
  "the laptop's hold to clear: its agent runs and the office can reach it, and what holds the laptop is not " +
  'something a rebuild is known to settle, so the laptop is kept';

/**
 * "Between turns", as one rule: the office terminal shows the pane idle, and it has been silent for
 * `heldInputIdleMs`. The policy decides with it, and the step that stops the laptop asks it again itself
 * (`DockerSupervisorLaptops`), so the two cannot differ. A pane with no time on it is not a reading.
 */
export function paneQuiet(
  reading: Pick<SupervisorObservation['session'], 'turn' | 'idleSince'>,
  now: number,
  policy: SupervisorPolicy = SUPERVISOR_POLICY
): boolean {
  return (
    reading.turn === 'idle' && reading.idleSince !== undefined && now - reading.idleSince >= policy.heldInputIdleMs
  );
}

/** The laptop's own read still says it is held or unfinished. Asked to be proved again by the step. */
function laptopHeld(observed: SupervisorObservation): readonly SupervisorPrecondition[] {
  const seen = observed.laptop.continuation;
  return seen && seen.state !== 'ready' ? ['laptop-held'] : [];
}

/**
 * The rebuild of a laptop that an agent may run in. It is the rule that was made for a terminal whose input is
 * held for good, and it serves every laptop that only a rebuild settles: the home directory and the conversation
 * saved in it are kept, so what a rebuild can cost is the turn in progress, and that is what is never given up.
 *
 * - The pane is seen idle and has been silent for `heldInputIdleMs`: the laptop is rebuilt (`proof`).
 * - A turn is in progress: it is waited for, however long it takes.
 * - The agent ended its turn with work left running: that is waited for until `backgroundGraceMs` after the office
 *   first saw it (`backgroundSince`), and then the idle laptop is rebuilt with it. A read inside the laptop that
 *   found work beside the agent, or could not say, is given the same time (`mayHoldOtherWork`).
 * - The office is not reading the pane. `unknown` is never treated as idle. A read made inside the laptop is asked
 *   first, and a laptop it shows to be empty is rebuilt at once. Otherwise the laptop is rebuilt `blindRebuildMs`
 *   after the problem was first seen (`agent-unreadable`): see `SUPERVISOR_POLICY` for why that long. The wait
 *   says when.
 *
 * The step proves the pane again itself, and confirms the discard only for the one recorded laptop
 * (`DockerSupervisorLaptops.rebuild`).
 */
function betweenTurnsGate(
  observed: SupervisorObservation,
  history: SupervisorHistory,
  now: number,
  policy: SupervisorPolicy,
  proof: readonly SupervisorPrecondition[]
): Gate {
  const { turn = 'unknown', idleSince } = observed.session;
  // Work the pane shows its agent left running, and work a read inside the laptop found beside the agent (a job
  // started detached, a tmux server of the employee's own): one and the same thing here.
  const background = observed.session.background === true || mayHoldOtherWork(observed);
  const watched = watchedSince(history);
  // Work left running has a clock of its own, from when it was first seen. An agent parked on a start-up screen
  // has no conversation that could have started any, so what its pane shows is given the short wait only.
  const grace = proof.includes('agent-parked-at-screen') ? policy.heldInputTurnMs : policy.backgroundGraceMs,
    leftSince = history.backgroundSince,
    overdue = leftSince !== undefined && now - leftSince >= grace;
  const quiet = paneQuiet(observed.session, now, policy);
  if (quiet && (!background || overdue)) return { kind: 'ok', preconditions: proof };
  if (quiet)
    return {
      kind: 'wait',
      waitingFor: HELD_INPUT_BACKGROUND_WAIT,
      ...(leftSince === undefined ? {} : { at: leftSince + grace }),
    };
  if (turn === 'working' || (turn === 'idle' && idleSince !== undefined))
    return { kind: 'wait', waitingFor: HELD_INPUT_WAIT[turn] };
  // A laptop that this read shows to be empty never comes here: `rebuildGate` decides for it.
  if (observed.laptop.provider === undefined) return { kind: 'ok', preconditions: ['no-agent-running'] };
  const at = watched + policy.blindRebuildMs;
  // A pane that cannot be read shows no work left running, but the read inside the laptop may have found some, or
  // may not have been able to say: that is given its time here as well.
  if (watched > 0 && now >= at && mayHoldOtherWork(observed) && !overdue)
    return {
      kind: 'wait',
      waitingFor: HELD_INPUT_BACKGROUND_WAIT,
      ...(leftSince === undefined ? {} : { at: leftSince + grace }),
    };
  if (watched > 0 && now >= at)
    return {
      kind: 'ok',
      preconditions: [...proof.filter((name) => name !== 'agent-between-turns'), 'agent-unreadable'],
    };
  return {
    kind: 'wait',
    waitingFor: `${HELD_INPUT_WAIT.unknown}; if there is still none, the laptop is rebuilt at ${when(at)}`,
    at,
  };
}

/**
 * A lost terminal whose input is held for good (`terminalHeldForGood`): the office can never type to that agent
 * again, so once its turn has ended, keeping it gains nothing, and a rebuild keeps its home directory and the
 * conversation saved in it. It was the first laptop to be rebuilt while its agent runs; the rule is
 * `betweenTurnsGate`, with the hold as what the step proves again.
 *
 * What runs in the laptop is asked only while the office cannot read the pane. A laptop that this read shows to be
 * empty has nothing to lose, and the rules of an empty laptop decide for it (`rebuildGate`).
 */
function heldInputRebuildGate(
  observed: SupervisorObservation,
  history: SupervisorHistory,
  _flags: SupervisorFlags,
  now: number,
  policy: SupervisorPolicy
): Gate {
  const { turn = 'unknown', idleSince } = observed.session,
    provider = observed.laptop.provider;
  const unread = turn === 'unknown' || (turn === 'idle' && idleSince === undefined);
  if (unread && provider !== undefined && provider !== 'running' && provider !== 'unknown')
    return rebuildGate(observed, history, now, policy);
  const limit = rebuildLimit(observed, history, now, policy, REBUILD_RUNNING_BY_HAND);
  if (limit) return limit;
  // A terminal whose input is held proves that hold again; an attach given up, with no terminal, proves the turn.
  const proof: SupervisorPrecondition =
    observed.session.inputHeld === true ? 'terminal-input-held' : 'agent-between-turns';
  return betweenTurnsGate(observed, history, now, policy, [proof]);
}

/**
 * Why a rebuild an escalation agent asked for may not run now, in words, or undefined when it may. The agent judges
 * the cause; every rule that keeps a ladder's own rebuild of a laptop an agent may run in from costing work is kept
 * here as it is there:
 *
 * - no operation of the office's own holds the employee, no rebuild is pending, and no plan move owns the laptop;
 * - the laptop layout and the limit per day (`rebuildLimit`);
 * - an agent runs in the laptop, or may: an empty or stopped laptop is left to the ladder, whose own rules for it
 *   (the stored home, the shared pool, work beside an exited agent) decide;
 * - between turns (`betweenTurnsGate`): the pane idle and silent for two minutes, and work left running, whether the
 *   pane shows it or the read inside the laptop found it (`mayHoldOtherWork`), given `backgroundGraceMs` from when
 *   it was first seen (`backgroundSince`). Only that proof is accepted: a pane the office does not read refuses.
 *
 * The office-wide spacing of such rebuilds, the owner's switch for repairs and the step's own proofs are kept by the
 * driver and the step, as for the ladder.
 */
export function requestedRebuildWait(
  observed: SupervisorObservation,
  history: SupervisorHistory,
  now: number,
  policy: SupervisorPolicy = SUPERVISOR_POLICY
): string | undefined {
  if (observed.busy) return 'an operation of the office holds this employee';
  if (observed.laptop.rebuildPending) return 'a rebuild of this laptop is already pending';
  if (moveOwnsLaptop(observed.move)) return 'a plan move owns this laptop';
  const limit = rebuildLimit(observed, history, now, policy, REBUILD_RUNNING_BY_HAND);
  if (limit?.kind === 'wait') return limit.waitingFor;
  if (limit?.kind === 'human') return limit.needsHuman;
  const provider = observed.laptop.provider;
  if (provider !== 'running' && provider !== 'unknown')
    return 'no agent is shown to run in the laptop; the office rebuilds an empty laptop itself, under its own rules';
  const between = betweenTurnsGate(observed, history, now, policy, ['agent-between-turns']);
  if (between.kind === 'ok' && between.preconditions?.includes('agent-between-turns')) return undefined;
  return between.kind === 'wait' ? between.waitingFor : "the office is not reading the agent's terminal";
}

/** Details of a `replace-sign-in` step that the policy reads. Written by the office's step, compared here. */
export const SIGN_IN_NO_FOLDER = 'the laptop has no sign-in folder of this plan to read';
export const SIGN_IN_NOWHERE = 'no usable sign-in of this plan is held anywhere';

/**
 * Putting the sign-in back was already answered for good for this problem, so it is not repeated and the next step
 * is considered at once. Two answers say so: the laptop holds a usable sign-in and its agent still shows the
 * screen (a client reads its sign-in when it starts, so placing the file again changes nothing), or the laptop has
 * no sign-in folder of this plan to put one into (only a new laptop gets one). A later step that was tried for
 * this problem says the same, because it is only reached past this one. So does a read of the plan's copies that
 * was made since and found a usable sign-in in the laptop: there is nothing left to place.
 */
function signInAnswered(observed: SupervisorObservation, history: SupervisorHistory): boolean {
  if (observed.laptopSignedIn === true) return true;
  const last = history.lastAction;
  if (!last || last.at < history.since) return false;
  if (last.action === 'relaunch-provider' || last.action === 'rebuild-laptop') return true;
  if (last.action !== 'replace-sign-in' || history.attempts['replace-sign-in']?.lastAt !== last.at) return false;
  return last.outcome === 'done' || (last.outcome === 'refused' && last.detail === SIGN_IN_NO_FOLDER);
}

/**
 * No copy of the plan's sign-in is known to work. Either the last look at every copy found none that can be used
 * (the office's own included, whatever its Plans page says of it), or the office is signed out of the plan and the
 * last look did not find or place a usable one in the laptop. A new agent or a new laptop would stop at the same
 * screen. A later read that found a usable sign-in in the laptop ends it at once: the plan was signed in, and the
 * reconciler has put the sign-in there.
 */
function signedInNowhere(observed: SupervisorObservation, history: SupervisorHistory): boolean {
  if (observed.laptopSignedIn === true) return false;
  const last = history.lastAction;
  const looked = last && last.at >= history.since && last.action === 'replace-sign-in' ? last : undefined;
  if (looked?.outcome === 'refused' && looked.detail === SIGN_IN_NOWHERE) return true;
  return observed.planSignedIn === false && looked?.outcome !== 'done';
}

/** What an agent stopped at the usage-limit menu waits for. */
function limitMenuWait(resetAt: number): string {
  return (
    `the plan's usage limit to reset at ${when(resetAt)}: a fresh start shows the same menu until then. The office ` +
    'moves the employee to a plan with room meanwhile, where one has room, and starts the agent again after the reset'
  );
}

/**
 * Starting an agent again that is parked on a provider start-up screen: a relaunch inside its laptop where the
 * office can do that, otherwise a rebuild, which keeps the home directory and continues the saved conversation.
 *
 * An agent on such a screen is in no turn: it has not reached its composer, so nothing of a conversation is running
 * that the step could discard. That is not assumed from the screen's name. The step is taken under the rule of
 * every laptop an agent may run in (`betweenTurnsGate`: the pane idle and silent, work left running waited for),
 * with one more demand of its own:
 *
 * - the office knows the screen by more than its words (`proof`): the live widget on the frame, or a launch of
 *   its own that has not shown a composer since. A conversation that quotes a screen shows the same words, and
 *   nothing is restarted for words. The step proves the screen again itself (`agent-parked-at-screen`).
 *
 * A rebuild keeps the limits every rebuild keeps, except that the limit per day only spaces it out
 * (`parkedRebuildLimit`), and a laptop that a read shows to be empty is left to the rules of an empty laptop, as for a
 * held terminal input. An employee a plan move owns is left to the move.
 *
 * A sign-in screen of a plan that is signed in nowhere is not restarted: the new agent would stop at the same
 * screen. That is the one thing said to a person here, and the office goes on reading. Nor is the provider's
 * usage-limit menu before the reset it states: the plan fallback moves the employee to a plan with room meanwhile.
 */
function parkedScreenGate(
  action: 'relaunch-provider' | 'rebuild-laptop',
  observed: SupervisorObservation,
  history: SupervisorHistory,
  flags: SupervisorFlags,
  now: number,
  policy: SupervisorPolicy
): Gate {
  const screen = observed.session.startupScreen;
  if (!screen?.proof || !observed.boxed || moveOwnsLaptop(observed.move)) return { kind: 'skip' };
  const relaunch = action === 'relaunch-provider';
  if (relaunch && (!flags.relaunchAvailable || observed.laptop.record?.version === 3)) return { kind: 'skip' };
  if (screen.kind === 'credential' && signedInNowhere(observed, history))
    return relaunch ? { kind: 'skip' } : { kind: 'human', needsHuman: signedOutEverywhere(observed) };
  // Neither a fresh start nor a new laptop answers the owner's choice; both would only meet it again.
  if (screen.kind === 'decision') return relaunch ? { kind: 'skip' } : { kind: 'human', needsHuman: CROSS_ACCOUNT_OWNER_ACTION };
  // A fresh start meets the same menu until the limit resets. The plan fallback moves the employee to a plan with
  // room meanwhile (plan-fallback.ts reads the same limit off this screen); nothing here would help before then.
  if (screen.resetAt !== undefined && now < screen.resetAt)
    return { kind: 'wait', waitingFor: limitMenuWait(screen.resetAt), at: screen.resetAt };
  if (!relaunch) {
    const { turn = 'unknown', idleSince } = observed.session,
      provider = observed.laptop.provider;
    const unread = turn === 'unknown' || (turn === 'idle' && idleSince === undefined);
    if (unread && provider !== undefined && provider !== 'running' && provider !== 'unknown')
      return rebuildGate(observed, history, now, policy);
    const limit = parkedRebuildLimit(observed, history, now, policy);
    if (limit) return limit;
  }
  const between = betweenTurnsGate(observed, history, now, policy, ['agent-parked-at-screen']);
  // A relaunch discards nothing but the parked agent, and only with the screen proved: it never goes ahead on a
  // read of what runs in the laptop alone.
  return relaunch && between.kind === 'ok' && !between.preconditions?.includes('agent-parked-at-screen')
    ? { kind: 'wait', waitingFor: HELD_INPUT_WAIT.unknown }
    : between;
}

/**
 * Starting an agent again whose pane says it is signed out (`signedOutAgent`), once the plan's sign-in was put into
 * its laptop: a relaunch where the office can do that, otherwise a rebuild, which keeps the home directory and
 * continues the saved conversation. The agent reached its composer, so this is the rule of every laptop an agent
 * runs in: between its turns (`betweenTurnsGate`), proved again by the step. Rebuilds are only spaced out by the
 * limit per day, as for a parked agent: the agent loses nothing to the try, and takes no turn without it. A plan
 * that is signed in nowhere is not restarted, as at the sign-in screen.
 */
function signedOutGate(
  action: 'relaunch-provider' | 'rebuild-laptop',
  observed: SupervisorObservation,
  history: SupervisorHistory,
  flags: SupervisorFlags,
  now: number,
  policy: SupervisorPolicy
): Gate {
  if (!observed.boxed || moveOwnsLaptop(observed.move)) return { kind: 'skip' };
  const relaunch = action === 'relaunch-provider';
  if (relaunch && (!flags.relaunchAvailable || observed.laptop.record?.version === 3)) return { kind: 'skip' };
  if (signedInNowhere(observed, history))
    return relaunch ? { kind: 'skip' } : { kind: 'human', needsHuman: signedOutEverywhere(observed) };
  const limit = relaunch
    ? undefined
    : spacedRebuildLimit(observed, history, now, policy, REBUILD_RUNNING_BY_HAND, 'whose agent is signed out');
  return limit ?? betweenTurnsGate(observed, history, now, policy, ['agent-between-turns']);
}

/**
 * The limits of a rebuild of a laptop whose agent is parked on a start-up screen. The layout is kept as for every
 * rebuild. The limit per day is not an end here: once it is spent, the next rebuild may run `parkedRebuildAfterMs`
 * after the last one, or when the day's limit lifts, whichever comes first. A start-up screen that a fresh laptop
 * showed again may be gone at the next one (the provider's notice ended, the client was updated, the plan's window
 * reset), and the parked agent loses nothing to the try.
 */
function parkedRebuildLimit(
  observed: SupervisorObservation,
  history: SupervisorHistory,
  now: number,
  policy: SupervisorPolicy
): Gate | undefined {
  return spacedRebuildLimit(
    observed,
    history,
    now,
    policy,
    REBUILD_RUNNING_BY_HAND,
    'whose agent is parked on a start-up screen'
  );
}

/**
 * The limits of a rebuild that discards neither a turn nor a conversation: the layout as for every rebuild, and a
 * limit per day that only spaces such rebuilds out. Once it is spent, the next one may run `parkedRebuildAfterMs`
 * after the last, or when the day's limit lifts, whichever comes first. `whose` names the laptop in the wait.
 */
function spacedRebuildLimit(
  observed: SupervisorObservation,
  history: SupervisorHistory,
  now: number,
  policy: SupervisorPolicy,
  byHand: string,
  whose: string
): Gate | undefined {
  const limit = rebuildLimit(observed, history, now, policy, byHand);
  if (limit?.kind !== 'wait' || limit.at === undefined) return limit;
  const last = Math.max(...history.rebuilds.filter((at) => now - at < DAY)),
    at = Math.min(limit.at, last + policy.parkedRebuildAfterMs);
  if (now >= at) return undefined;
  return {
    kind: 'wait',
    waitingFor:
      `the next rebuild of this laptop at ${when(at)}: the daily limit on rebuilds of one laptop ` +
      `(${policy.rebuildsPerDay}) is spent, and a laptop ${whose} is rebuilt ` +
      `again ${Math.round(policy.parkedRebuildAfterMs / (60 * MINUTE))} hours after the last one`,
    at,
  };
}

/**
 * What holds this employee is that their agent is gone from a laptop that is itself ready: the laptop's own read
 * confirms no running agent, or the office saw the agent exit. Read from the classification, as `unrecognizedCode`.
 */
function agentExited(base: Pick<SupervisorClassification, 'code' | 'fingerprint'> | undefined): boolean {
  if (!base) return false;
  if (base.fingerprint === 'provider-dead') return true;
  return base.fingerprint.startsWith('code:') && supervisorCodeKind(base.fingerprint.slice(5)) === 'provider';
}

/**
 * The limits of a rebuild of a ready laptop whose agent has exited. The office cannot start an agent again inside
 * its laptop, so this rebuild is the employee's only way back, and it gives up nothing: no turn runs, the
 * conversation is in the home directory the rebuild keeps, and `rebuildGate` still asks for a read that finds no
 * agent and waits for work left beside one. The limit per day therefore only spaces these rebuilds out, as for an
 * agent parked on a start-up screen, so that an agent which ends several times in a day is not left out of the
 * office until the day is over.
 */
function exitedRebuildLimit(
  observed: SupervisorObservation,
  history: SupervisorHistory,
  now: number,
  policy: SupervisorPolicy
): Gate | undefined {
  return spacedRebuildLimit(observed, history, now, policy, REBUILD_BY_HAND, 'whose agent has exited');
}

/**
 * A laptop that nothing runs in is rebuilt as soon as a fresh read says so: its agent exited, was never started, or
 * the laptop is stopped or gone. Nothing can be lost with it.
 *
 * A laptop an agent runs in is rebuilt between that agent's turns (`betweenTurnsGate`), never in the middle of
 * one. `unknown`, a read that could not say what runs there, is never treated as absence: it is asked again until
 * the problem has stood for `stalledAfterMs`, and from then on the laptop is treated as one an agent runs in.
 *
 * A code the office does not recognize (`base`) is watched for `unrecognizedAfterMs` before any of this.
 */
function rebuildGate(
  observed: SupervisorObservation,
  history: SupervisorHistory,
  now: number,
  policy: SupervisorPolicy,
  base?: Pick<SupervisorClassification, 'code' | 'fingerprint'>
): Gate {
  // The limit per day is not asked of a laptop that may have been stopped from outside until the read that says
  // whether anything of this employee runs has been made: with a laptop running, it holds as for any other.
  const outside =
    (holderStopped(observed) || gpuRefusedLaptop(observed)) &&
    (observed.laptop.provider ?? 'no-laptop') === 'no-laptop';
  // An agent that has exited leaves a laptop whose rebuild gives nothing up (`exitedRebuildLimit`). A read that
  // found an agent after all, or could not say, takes that away: such a laptop keeps the limit per day.
  const seen = observed.laptop.provider,
    exited = agentExited(base) && seen !== 'running' && seen !== 'unknown';
  const limit =
    exited && !outside
      ? exitedRebuildLimit(observed, history, now, policy)
      : rebuildLimit(observed, history, now, policy, REBUILD_BY_HAND, !outside);
  if (limit) return limit;
  const watched = watchedSince(history),
    settles = watched + policy.unrecognizedAfterMs;
  if (base && unrecognizedCode(base) && now < settles)
    return {
      kind: 'wait',
      waitingFor: `the code to clear by itself; if it still stands, the laptop is treated as held at ${when(settles)}`,
      at: settles,
    };
  // With the owner's switch for repairs off the office neither reads what runs in the laptop nor starts the
  // stopped pool. What the owner is told then is the pool, which comes before any rebuild by hand.
  const stopped = poolWait(observed, now, policy);
  if (stopped?.kind === 'human' && observed.laptop.poolDetail?.repairOff) return stopped;
  const provider = observed.laptop.provider;
  if (provider === 'unknown' && !(watched > 0 && now - watched >= policy.stalledAfterMs))
    return { kind: 'wait', waitingFor: 'a confirmed read of what is running in the laptop' };
  if (provider === 'running' || provider === 'unknown') {
    // An agent runs there, or may. Such a laptop is rebuilt only for what the laptop itself reports: its own read,
    // made in this pass, must say that it is held or unfinished. A read that says ready, or no read at all, leaves
    // only the office's secondary reports (its last attach, a health reading), and none of those is a reason to
    // discard a laptop whose own read finds nothing wrong. The steps that discard nothing go on.
    if (!laptopHeld(observed).length) return { kind: 'wait', waitingFor: READY_AND_RUNNING };
    // A working agent is given up, between its turns, for a cause a rebuild is known to settle. For any other
    // hold (a step to send again, a read that never succeeds, a set-up that stopped) it is given up only when the
    // office cannot reach it at all: an employee nobody can talk to is not kept for the sake of a turn nobody sees.
    if (base && unrecognizedCode(base) && agentReachable(observed))
      return { kind: 'wait', waitingFor: UNLISTED_REACHABLE };
    if (!rebuildCause(observed) && paneRead(observed.session)) return { kind: 'wait', waitingFor: REACHABLE_AGENT };
    return betweenTurnsGate(observed, history, now, policy, ['agent-between-turns', 'laptop-held']);
  }
  // No laptop of this employee runs, and no other laptop of the box does either: that is what a host restart
  // looks like. The office recovers the shared pool itself, and no laptop is rebuilt before that: a rebuild
  // retires the laptop record the recovery reads, and a fresh laptop could not be set up without the pool.
  // A pool the office could not read holds the rebuild back only for a while: see `poolWait`. Before the office
  // has looked at all, a box in which no laptop is attached is waited for.
  const unseen = observed.laptop.poolAlive === false && observed.laptop.pool === undefined;
  const pool =
    provider !== 'no-laptop'
      ? undefined
      : (poolWait(observed, now, policy, true) ??
        (unseen ? { kind: 'wait' as const, waitingFor: POOL_WAIT } : undefined));
  if (pool) return pool;
  // A finding that stops the rebuild is known without asking again what runs in the laptop.
  const stored = observed.laptop.storedHome,
    home = (found: SupervisorStoredHome | undefined) =>
      storedHomeGate(found, observed.laptop.storedHomeDetail, now, policy);
  if (stored !== undefined && home(stored).kind !== 'ok') return home(stored);
  if (provider === undefined) return { kind: 'ok', preconditions: ['no-agent-running'] };
  const left = exitedBesideWork(observed, history, now, policy);
  if (left) return left;
  // Only a finished laptop that is stopped has a stored home to compare with what its holder recorded.
  const finished = ['ready', 'provider-issued'].includes(observed.laptop.record?.phase ?? '');
  const allowed: Gate = provider === 'no-laptop' && finished ? home(stored) : { kind: 'ok' };
  return allowed.kind === 'ok' && stoppedFromOutside(observed) ? { ...allowed, uncounted: true } : allowed;
}

const EXITED_WORK_WAIT = 'the work that still runs in the laptop, beside an agent that has exited, to finish';

/**
 * The laptop runs and its agent does not (`exited`, `absent`), but the read inside the laptop found other work
 * there, or could not say whether there is any (`mayHoldOtherWork`): a job the agent started detached before it
 * ended, a tmux server of the employee's own. A rebuild would end it without a word. It is given the grace of work
 * an agent left running, from when the office first saw it (`backgroundSince`), and the laptop is rebuilt after
 * that. Only a read that found nothing beside the agent lets the laptop be rebuilt at once. Where the office makes
 * no such read at all, nothing is known either way and the laptop is rebuilt as before.
 */
function exitedBesideWork(
  observed: SupervisorObservation,
  history: SupervisorHistory,
  now: number,
  policy: SupervisorPolicy
): Gate | undefined {
  const provider = observed.laptop.provider;
  if ((provider !== 'exited' && provider !== 'absent') || !mayHoldOtherWork(observed)) return undefined;
  const since = history.backgroundSince;
  if (since !== undefined && now - since >= policy.backgroundGraceMs) return undefined;
  return {
    kind: 'wait',
    waitingFor: EXITED_WORK_WAIT,
    ...(since === undefined ? {} : { at: since + policy.backgroundGraceMs }),
  };
}

const STORAGE_UNCONFIRMED = 'DOCKER_CONTINUATION_STORAGE_UNCONFIRMED';

/** The laptop's own read says the container that holds its home and Nix directories open is not running. */
function holderStopped(observed: SupervisorObservation): boolean {
  const seen = observed.laptop.continuation;
  return seen?.state === 'held' && seen.code === STORAGE_UNCONFIRMED;
}

/**
 * A laptop that was stopped from outside: a fresh read finds no laptop of this employee running, and the laptop's
 * storage holder is stopped as well. A holder runs nothing of the employee's and never stops with its laptop: a
 * laptop that crashes, is killed for memory or is stopped by hand leaves its holder running. Both are down
 * together after the host or the container engine restarted.
 *
 * Rebuilding such a laptop discards nothing that runs and says nothing about whether an earlier rebuild held: the
 * laptop did hold, and the host went down. So it is neither held back by the limit of rebuilds per day nor
 * counted against it (`uncounted`). Without this, a third host restart within a day would keep every employee out
 * of the office until the first of that day's rebuilds was a day old. Everything else a rebuild needs still
 * holds: the layout, the pool, the stored home, the attempts of a round and the switch for repairs.
 */
function stoppedFromOutside(observed: SupervisorObservation): boolean {
  return observed.laptop.provider === 'no-laptop' && (holderStopped(observed) || gpuRefusedLaptop(observed));
}

const GPU_UNAVAILABLE = 'DOCKER_CONTINUATION_GPU_UNAVAILABLE';

/**
 * The laptop's own read says the container engine refused it the deployment's GPU, so it never started. Like a
 * laptop stopped from outside, nothing ran in it and its rebuild says nothing about whether an earlier one held:
 * the rebuild makes it without the GPU, so it is neither held back by the limit per day nor counted against it.
 * A rebuild that gives the GPU back is counted (`gpuReturnGate`), so a GPU that is refused again cannot loop.
 */
function gpuRefusedLaptop(observed: SupervisorObservation): boolean {
  const seen = observed.laptop.continuation;
  return seen?.state === 'held' && seen.code === GPU_UNAVAILABLE;
}

const STORED_HOME_REREAD =
  'The office reads the home again about every ten minutes and rebuilds the laptop by itself once ';
const APPROVE_ONE_LAPTOP = 'approve this one laptop: POST /api/company/employees/:id/docker-storage/device-approval';
const STORED_HOME_RENUMBERED_FACT =
  "The filesystem this employee's home is on has a new device number since their laptop was built. Both recorded " +
  'directories are otherwise unchanged (inode, owner, mode). ';
const STORED_HOME_ABSENT_FACT =
  "This employee's laptop container no longer exists, so the office compares the directory at their home path " +
  'with its own record of the filesystem their home is on. ';
/** Why a new device number is not accepted, and exactly what settles it. */
const STORED_HOME_RENUMBERED: Readonly<Record<string, string>> = {
  'no-record-no-grant':
    STORED_HOME_RENUMBERED_FACT +
    'The office holds no record of its own of that filesystem, and the company setting acceptStorageRenumbering is ' +
    'off, so the laptop is not rebuilt onto it. Set acceptStorageRenumbering to true (PUT /api/company/settings) ' +
    'and the office rebuilds the laptop at its next read, within ten minutes; or ' +
    APPROVE_ONE_LAPTOP +
    '.',
  'record-names-other-directories':
    STORED_HOME_RENUMBERED_FACT +
    "The office's own record of this employee's storage names other directories, so it proves nothing here, and " +
    'acceptStorageRenumbering applies only where the office holds no record. To accept this home, ' +
    APPROVE_ONE_LAPTOP +
    '. ' +
    STORED_HOME_REREAD +
    'it is approved.',
  'grant-names-other-directories':
    STORED_HOME_RENUMBERED_FACT +
    "The office holds no record of its own of this employee's storage. What the company setting " +
    'acceptStorageRenumbering accepted for them earlier names other directories, so it proves nothing here, and the ' +
    'setting does not accept directories other than the ones it accepted. To accept this home, ' +
    APPROVE_ONE_LAPTOP +
    '. ' +
    STORED_HOME_REREAD +
    'it is approved.',
  'absent-no-record-no-grant':
    STORED_HOME_ABSENT_FACT +
    'The office holds no record of its own of the filesystem their home is on, so nothing proves that the ' +
    'directory at the recorded path is their home, and the company setting acceptStorageRenumbering is off, so the ' +
    'laptop is not rebuilt onto it. Set acceptStorageRenumbering to true (PUT /api/company/settings) and the ' +
    'office rebuilds the laptop at its next read, within ten minutes, when what is at the two paths is what the ' +
    'laptop ran with: the home and the Nix directory real directories on one ext4 filesystem, and the home owned ' +
    "by the laptop's user and group. Or rebuild this one laptop onto the directory that is there: " +
    REBUILD_BY_HAND,
  'absent-grant-withdrawn':
    STORED_HOME_ABSENT_FACT +
    'The office holds no record of its own of the filesystem their home is on. It accepted this home earlier under ' +
    "the company setting acceptStorageRenumbering, and that acceptance is the setting's word, not a proof; the " +
    'setting is off now, so the laptop is not rebuilt onto it. Set acceptStorageRenumbering to true again (PUT ' +
    '/api/company/settings) and the office rebuilds the laptop at its next read, within ten minutes. Or rebuild ' +
    'this one laptop onto the directory that is there: ' +
    REBUILD_BY_HAND,
  'grant-withdrawn':
    STORED_HOME_RENUMBERED_FACT +
    'The office holds no record of its own of that filesystem. It accepted these directories earlier under the ' +
    "company setting acceptStorageRenumbering, and that acceptance is the setting's word, not a proof; the setting " +
    'is off now, so the laptop is not rebuilt onto it. Set acceptStorageRenumbering to true again (PUT ' +
    '/api/company/settings) and the office rebuilds the laptop at its next read, within ten minutes; or ' +
    APPROVE_ONE_LAPTOP +
    '.',
  'absent-record-unreadable':
    STORED_HOME_ABSENT_FACT +
    "The office's record of employee storage (docker-storage-identity.jsonl in the office data directory) holds a " +
    'line that does not read, so it proves nothing, and acceptStorageRenumbering applies only where the office ' +
    'holds no record. To rebuild this laptop onto the directory that is there: ' +
    REBUILD_BY_HAND,
  'record-unreadable':
    STORED_HOME_RENUMBERED_FACT +
    "The office's record of employee storage (docker-storage-identity.jsonl in the office data directory) holds a " +
    'line that does not read, so it proves nothing, and acceptStorageRenumbering applies only where the office ' +
    'holds no record. The office sets that file aside and begins a new one the next time a running laptop is ' +
    'recorded. To accept this home now, ' +
    APPROVE_ONE_LAPTOP +
    '.',
  'not-one-ext4-filesystem':
    STORED_HOME_RENUMBERED_FACT +
    'They are not on one ext4 filesystem, which is the only case the verifier can confirm under a new device ' +
    'number, so neither the office nor an approval can accept it. To accept the directories that are there: ' +
    REBUILD_BY_HAND,
  'verifier-refused':
    STORED_HOME_RENUMBERED_FACT +
    'The verifier refused the filesystem it was asked to confirm: it changed between two reads, or it is not the ' +
    'one that was named. ' +
    STORED_HOME_REREAD +
    'the verifier confirms it.',
};
const STORED_HOME_CHANGED =
  "The directories at this employee's home path no longer match what was recorded when their laptop was built, and " +
  'the recovery helper image this office is configured with cannot say whether only the device number changed: it ' +
  'was built before that read existed. The laptop is not rebuilt onto them. Configure the office with a recovery ' +
  'helper image built from its own source (recoveryHelperImageId), or ' +
  APPROVE_ONE_LAPTOP +
  '. ' +
  STORED_HOME_REREAD +
  'the recorded directories are confirmed.';
/** What is needed once the office has not been able to read a stored home for `storedHomeUnreadMs`, by cause. */
const STORED_HOME_UNREAD: Readonly<Record<string, string>> = {
  'verifier-image-missing':
    'the recovery helper image this office is configured with (recoveryHelperImageId) is not in the container ' +
    'engine. Load that image, or configure the office with one that is loaded',
  'verifier-lacks-command':
    'the recovery helper image this office is configured with was built before the read of what is mounted ' +
    'existed, and gave no answer to the comparison either. Configure the office with a recovery helper image ' +
    'built from its own source (recoveryHelperImageId)',
  'verifier-timed-out':
    'the read by the recovery helper did not answer within thirty seconds, each time it was tried. The host is ' +
    'too busy for it, or the container engine does not start the helper',
  'verifier-failed': 'the recovery helper ended with an error the office does not recognize',
  'receipt-unreadable':
    "the storage holder of this laptop, or the holder's own record of the two directories, can no longer be " +
    'read: the holder container is gone or was changed, so there is nothing to compare the home with',
  'laptop-unreadable': 'the laptop container that the record names cannot be inspected, so its mounts are not known',
  'read-refused': 'the office was not allowed to make the read for this employee',
};
const STORED_HOME_DIFFERENT =
  "The directory at this employee's home path is not the one their laptop was built on (another inode, owner or " +
  'mode), which is what a different or missing disk at that path looks like. The office will not start them on ' +
  'it. Once the right filesystem is mounted, the office finds the recorded directory at its next read, about ' +
  'every ten minutes, and rebuilds the laptop by itself. To accept the directory that is there now instead: ' +
  REBUILD_BY_HAND;

/**
 * A rebuilt laptop is bound to the home path of the laptop it replaces. Before a stopped laptop is rebuilt, the
 * office reads whether that path still holds the recorded directory. The rebuild goes ahead on a confirmed home
 * and in an office that has no verifier at all. A finding against the home stops it, and so does a read that
 * could not tell. Each is read again later: nothing here is final.
 *
 * This gate is asked for the laptop a fresh read found stopped. A rebuild that reaches a stopped laptop by another
 * way (a laptop the office could not read for hours is rebuilt as one an agent may run in) meets the same read in
 * the step itself (`DockerSupervisorLaptops.rebuild`), which makes it for every stopped, finished laptop.
 */
function storedHomeGate(
  stored: SupervisorStoredHome | undefined,
  detail: SupervisorObservation['laptop']['storedHomeDetail'],
  now: number,
  policy: SupervisorPolicy
): Gate {
  if (stored === 'renumbered')
    return {
      kind: 'human',
      needsHuman: STORED_HOME_RENUMBERED[detail?.cause ?? ''] ?? STORED_HOME_RENUMBERED['no-record-no-grant']!,
    };
  if (stored === 'different') return { kind: 'human', needsHuman: STORED_HOME_DIFFERENT };
  if (stored === 'changed') return { kind: 'human', needsHuman: STORED_HOME_CHANGED };
  if (stored === 'unknown') {
    // Could not tell. It is waited for and read again, and never taken for a home that may be rebuilt on. Once
    // that has lasted, the cause is said: the alternative would be to risk an employee's home.
    const lasted = detail && now - detail.since >= policy.storedHomeUnreadMs;
    if (!lasted) return { kind: 'wait', waitingFor: "a read of the laptop's stored home directory" };
    return {
      kind: 'human',
      needsHuman:
        `The office cannot tell whether this employee's home is still the one their laptop was built on, so it does ` +
        `not rebuild the laptop: ${STORED_HOME_UNREAD[detail.cause ?? ''] ?? 'the read gave no answer'} ` +
        `(${detail.reads} reads in a row since ${when(detail.since)}). It goes on reading, at most every ten minutes, ` +
        'and rebuilds the laptop by itself once the read confirms the home. To rebuild onto the directory that is ' +
        `there without that proof: ${REBUILD_BY_HAND}`,
    };
  }
  // Not read yet, or read and nothing found against it: the driver reads it where it has not, and the step is
  // told that it was asked for and reads it once more itself.
  return { kind: 'ok', preconditions: ['stored-home'] };
}

/**
 * The office's own look found the pool's anchor stopped, or a recovery of it open, and no other laptop of the box
 * is attached. A pool it could not read is not known to be down.
 */
function poolDown(observed: SupervisorObservation): boolean {
  return observed.laptop.pool === 'down' && observed.laptop.poolAlive !== true;
}

/** Another laptop of the box is attached, or the office's own look found the pool's anchor running, or found
 * that no laptop record names a pool at all, so that there is nothing to wait for. */
function poolUsable(observed: SupervisorObservation): boolean {
  return observed.laptop.poolAlive === true || observed.laptop.pool === 'up' || observed.laptop.pool === 'none';
}

/**
 * The request sent again was already answered for good.
 *
 * `continue` says the record has a step it has not issued yet. It does not say the laptop's hold stands in front of
 * that step: a request whose image, limits or container no longer match is refused before anything is issued, and
 * the read goes on offering `continue`. One re-send finds out. Once the service has refused it with a code that
 * only a fresh laptop settles, the same request is not sent for that hold again and the next rung is considered at
 * once. `retry`, `repair` and `repair-pool` are offered for the hold itself and keep their attempts.
 *
 * The refusal counts while it belongs to this episode and to this problem: it is the hold the laptop shows now, or
 * it was given since this problem was first seen.
 */
function resendAnswered(offered: readonly string[], code: string | undefined, history: SupervisorHistory): boolean {
  const last = history.lastAction;
  if (!last || last.action !== 'resend-continuation' || last.outcome !== 'refused' || !last.detail) return false;
  if (!offered.every((name) => name === 'continue')) return false;
  if (history.attempts['resend-continuation']?.lastAt !== last.at) return false;
  if (!FRESH_LAPTOP_KINDS.includes(supervisorCodeKind(last.detail))) return false;
  return last.detail === code || last.at >= history.since;
}

/**
 * The reconnect of a terminal whose input is held for good was already answered for good.
 *
 * Every attach of such a terminal is refused, whatever the laptop's health, so the six nudges and their backoff
 * would only keep the employee out of reach. One refusal for this problem is the answer: the nudge is not repeated
 * and the next rung is considered at once. A rebuild that was tried for this problem says the same, because it is
 * only reached past this rung; without that, a rebuild that was refused would send the ladder back to a nudge.
 */
function reconnectAnswered(history: SupervisorHistory): boolean {
  const last = history.lastAction;
  if (!last || last.at < history.since) return false;
  if (last.action === 'rebuild-laptop') return true;
  return (
    last.action === 'reconnect-viewer' &&
    last.outcome === 'refused' &&
    history.attempts['reconnect-viewer']?.lastAt === last.at
  );
}

function gate(
  action: SupervisorAction,
  observed: SupervisorObservation,
  history: SupervisorHistory,
  flags: SupervisorFlags,
  now: number,
  policy: SupervisorPolicy,
  /** `terminalHeldForGood` for this observation. */
  heldInput = false,
  /** What this observation was classified as, for the rules that depend on its code. */
  base?: Pick<SupervisorClassification, 'code' | 'fingerprint'>
): Gate {
  const seen = observed.laptop.continuation;
  switch (action) {
    case 'resend-continuation': {
      // Offered by the operation itself, and never for a plan move's private record.
      const offered = seen?.allowedActions.filter((name) => RESENDABLE.includes(name)) ?? [];
      if (
        !observed.laptop.record ||
        observed.laptop.record.version === 3 ||
        !offered.length ||
        resendAnswered(offered, seen?.code, history)
      )
        return { kind: 'skip' };
      // No step of a set-up and no repair in place gets past a stopped anchor, so none is spent against one, nor
      // against a pool the office is still finding out about.
      return poolWait(observed, now, policy, true) ?? { kind: 'ok' };
    }
    case 'apply-standing-limits': {
      // The owner's standing default is the most restrictive limits approved for the other employees
      // (docker-standing-defaults.ts). The office never makes up a number: with none approved anywhere it has
      // nothing to give, and that, like the owner's switch, is said.
      const standing = observed.laptop.standing;
      if (observed.laptop.policyApproved) return { kind: 'skip' };
      if (standing?.enabled && standing.limits) return { kind: 'ok' };
      return {
        kind: 'human',
        needsHuman:
          standing && !standing.enabled
            ? `${STANDING_OFF} ${OWNER_STEPS[POLICY_REQUIRED]}`
            : `No employee of this office has approved resource limits, so the office has no approved value to give this one. ${OWNER_STEPS[POLICY_REQUIRED]}`,
      };
    }
    case 'start-continuation': {
      // A fresh laptop cannot be set up while the pool's anchor is stopped or a recovery of it is open. A pool the
      // office could not read yet holds the start for a bounded time, so that the round's starts are not used up
      // in the minutes after a host restart; after that it is tried, as it always was.
      const pool = poolWait(observed, now, policy, true);
      if (pool) return pool;
      // A new hire's first laptop is built with the standing layout; an office with none has nothing to build with.
      const first = observed.laptop.firstLaptop && observed.laptop.source !== 'stopped';
      const layout = first ? layoutGate(observed, FIRST_LAPTOP_BY_HAND) : undefined;
      if (layout) return layout;
      return (observed.laptop.source === 'stopped' || observed.laptop.firstLaptop) && observed.laptop.policyApproved
        ? { kind: 'ok' }
        : { kind: 'wait', waitingFor: 'a stopped laptop source and approved resource limits' };
    }
    case 'continue-move':
      return continueMoveGate(observed, history, now, policy);
    case 'reconnect-viewer':
      // A session outside a laptop has no laptop record to judge by: the wake itself decides.
      if (!observed.boxed) return { kind: 'ok' };
      return observed.laptop.record &&
        ['ready', 'provider-issued'].includes(observed.laptop.record.phase) &&
        !(heldInput && reconnectAnswered(history))
        ? { kind: 'ok' }
        : { kind: 'skip' };
    case 'replace-sign-in':
      // Only for a laptop parked on the provider's own sign-in screen. A plan move that waits for a sign-in keeps
      // its own record, and a supervisor that is switched off describes the screen as it always did. What a closed
      // move still owes owns no laptop (`moveOwnsLaptop`).
      return flags.enabled &&
        flags.signInRepairAvailable === true &&
        observed.boxed &&
        !moveOwnsLaptop(observed.move) &&
        (observed.session.startupScreen?.kind === 'credential' || base?.fingerprint === SIGNED_OUT_PROBLEM) &&
        !signInAnswered(observed, history)
        ? { kind: 'ok' }
        : { kind: 'skip' };
    case 'relaunch-provider':
      // An agent on a start-up screen is started again only on proof that it is parked there.
      if (observed.session.startupScreen) return parkedScreenGate(action, observed, history, flags, now, policy);
      if (base?.fingerprint === SIGNED_OUT_PROBLEM) return signedOutGate(action, observed, history, flags, now, policy);
      return flags.relaunchAvailable && observed.laptop.record?.version !== 3 ? { kind: 'ok' } : { kind: 'skip' };
    case 'abandon-move':
      return abandonMoveGate(observed, history, now, policy);
    case 'rebuild-laptop':
      // A new laptop would join the same pool and be held by the same thing. The office goes on putting the
      // pool's limits back in place (see `EmployeeSupervisor`); the sentence is shown while it does.
      if (seen?.code && SHARED_POOL_CODES.has(seen.code)) return { kind: 'human', needsHuman: REPAIR_POOL_BY_HAND };
      if (base?.code === SUPERVISOR_GPU_RETURNED) return gpuReturnGate(observed, history, now, policy);
      if (observed.session.startupScreen) return parkedScreenGate(action, observed, history, flags, now, policy);
      if (base?.fingerprint === SIGNED_OUT_PROBLEM) return signedOutGate(action, observed, history, flags, now, policy);
      return heldInput
        ? heldInputRebuildGate(observed, history, flags, now, policy)
        : rebuildGate(observed, history, now, policy, base);
  }
}

const TIER_OFF: Readonly<Record<SupervisorTier, string>> = {
  retry: 'Automatic retries are switched off (company setting supervisorEnabled).',
  repair: 'Automatic repairs are switched off (company setting supervisorAutoRepair).',
};

const BY_HAND: Readonly<Record<SupervisorAction, string>> = {
  'resend-continuation':
    'Continue the laptop: POST /api/company/employees/:id/docker-continuation with its original request.',
  'apply-standing-limits': OWNER_STEPS[POLICY_REQUIRED]!,
  'start-continuation': 'Start the laptop: GET …/docker-policy, then POST …/docker-continuation.',
  'continue-move': 'Continue the move: POST /api/plans/moves/:id/resolve with action continue-original.',
  'reconnect-viewer': 'Reconnect the terminal from the employee card, or wake the employee.',
  'replace-sign-in': 'Switch them on and the office puts the sign-in back itself.',
  'relaunch-provider': 'Restart the agent in its laptop.',
  'abandon-move': 'Abandon the move: POST /api/plans/moves/:id/abandon, then rebuild the laptop.',
  'rebuild-laptop': REBUILD_BY_HAND,
};

/**
 * When the ladder starts again: `ladderRestartMs` after the newest attempt of any rung. At that time
 * `rollSupervisorHistory` clears the attempt counts, whatever the path and whatever stopped it, so no ladder ends
 * for good. Undefined while no attempt is counted. The limit on rebuilds per day is kept across rounds.
 */
export function ladderRestartAt(
  history: Pick<SupervisorHistory, 'attempts'>,
  policy: SupervisorPolicy = SUPERVISOR_POLICY
): number | undefined {
  const times = Object.values(history.attempts).map((attempt) => attempt.lastAt);
  return times.length ? Math.max(...times) + policy.ladderRestartMs : undefined;
}

/** What an employee waits for while the office terminal works through a provider's first-run screens. */
const FIRST_RUN_WAIT = 'the office to finish answering the start-up screen';

/** What an employee waits for while the office's laptop configuration is no longer the one it started with. */
const OFFICE_RESTART_WAIT = 'the office to restart itself and read its laptop configuration again';

/** The rungs one observation may climb. A condition with none has no automatic step. */
function ladderPath(base: SupervisorClassification, heldInput: boolean, stalled: boolean): readonly SupervisorAction[] {
  if (heldInput) return SUPERVISOR_HELD_INPUT_PATH;
  if (base.code === NO_POLICY || base.code === POLICY_REQUIRED) return SUPERVISOR_LIMITS_PATH;
  // The wait for the office's own restart is no laptop's fault, and a start-up screen has its own steps.
  if (stalled && base.condition === 'starting' && base.code !== RUNTIME_CHANGED) return SUPERVISOR_STALLED_PATH;
  return SUPERVISOR_PATHS[base.condition] ?? [];
}

/** The condition a base condition is reported as once its ladder has reached a given rung. */
function reported(base: SupervisorCondition, rung: SupervisorAction | undefined): SupervisorCondition {
  if (base === 'move-held-retryable' && rung === 'abandon-move') return 'move-held-dead-end';
  if (base === 'held-retryable' && rung === 'rebuild-laptop') return 'held-needs-rebuild';
  // A laptop that never finished starting is held once its ladder has reached the rebuild.
  if (base === 'starting' && rung === 'rebuild-laptop') return 'held-needs-rebuild';
  return base;
}

const BUSY: Readonly<Record<SupervisorBusy, string>> = {
  'continuation-flight': 'a laptop set-up step that is running',
  'laptop-operation': 'another laptop operation that is running',
  'owner-stop-pending': 'an owner stop that the laptop has not confirmed',
  'recovery-pending': 'an owner recovery operation that is open',
  'lifecycle-in-progress': 'a start or stop of the session that is running',
  'publication-unconfirmed': 'the office to confirm its last saved record',
  'view-restoring': 'the office to attach its terminal again after the office started',
};

function backoff(rung: SupervisorRung, count: number): number {
  return rung.backoffMs[Math.min(count, rung.backoffMs.length) - 1] ?? 0;
}

/**
 * The whole decision for one employee: its condition, sentence and the single next step.
 *
 * At most one action is returned. An action is returned only when its rung has attempts left, its tier is switched
 * on, nothing else is working on the employee and its own gate passes; `next.at` says when it may run.
 *
 * A ladder whose rungs are all used does not end. `next.at` then says when it starts again (`ladderRestartAt`), and
 * a limit that pauses a step says when it lifts.
 */
export function assessEmployee(
  observed: SupervisorObservation,
  history: SupervisorHistory,
  flags: SupervisorFlags,
  now: number,
  policy: SupervisorPolicy = SUPERVISOR_POLICY
): SupervisorAssessment {
  const base = classifyEmployee(observed),
    heldInput = terminalHeldForGood(observed, base.condition) || attachGivenUp(observed, base, history, now);
  // A laptop that has been starting or between states for too long. Its ladder counts from that moment.
  const stalledFrom =
      (base.condition === 'starting' || base.condition === 'waiting-first-run-screen') &&
      history.transitSince !== undefined
        ? history.transitSince + policy.stalledAfterMs
        : undefined,
    stalled = stalledFrom !== undefined && now >= stalledFrom,
    path = ladderPath(base, heldInput, stalled && observed.boxed),
    clock = path === SUPERVISOR_STALLED_PATH ? { ...history, since: stalledFrom!, watchSince: stalledFrom! } : history;
  const result = (
    next: SupervisorNextStep,
    rung?: SupervisorAction,
    // `null`: nobody is asked for anything, whatever the classification alone would say.
    needsHuman: string | null | undefined = base.needsHuman
  ): SupervisorAssessment => ({
    condition: reported(base.condition, rung),
    sentence: base.sentence,
    ...(base.code ? { code: base.code } : {}),
    fingerprint: base.fingerprint,
    next,
    ...(needsHuman ? { needsHuman } : {}),
  });
  const idle = (waitingFor?: string, at?: number): SupervisorNextStep => ({
    action: null,
    ...(at === undefined ? {} : { at }),
    ...(waitingFor ? { waitingFor } : {}),
    preconditions: [],
  });
  if (!path.length) {
    if (base.code === RUNTIME_CHANGED) return result(idle(OFFICE_RESTART_WAIT));
    if (base.code === OWNER_DECISION_SCREEN && observed.session.startupScreen?.decisionAge?.expired)
      return result(idle('a scoped answer to the cross-account prompt, which has stayed on the same choice for at least 15 minutes'));
    // A screen the office is answering has its own short clock: the scan ends within minutes, and the screen is
    // then gone or the agent is started again (`stuck-first-run-screen`). It is never called stalled.
    if (base.condition === 'waiting-first-run-screen') return result(idle(FIRST_RUN_WAIT));
    return result(
      idle(),
      undefined,
      stalled
        ? 'This has not changed for a while. Read the laptop: GET /api/company/employees/:id/docker-policy.'
        : base.needsHuman
    );
  }
  // A sign-in the office is putting back itself asks nobody for anything, until an attempt found none to place.
  const last = history.lastAction;
  const placing = (action: SupervisorAction): null | undefined =>
    action === 'replace-sign-in' && !(last?.action === action && ['refused', 'failed'].includes(last.outcome))
      ? null
      : undefined;
  for (const action of path) {
    const rung = policy.ladder[action],
      tried = history.attempts[action] ?? { count: 0, lastAt: 0 },
      allowed = gate(action, observed, clock, flags, now, policy, heldInput, base);
    if (allowed.kind === 'skip') continue;
    if (tried.count >= rung.maxAttempts) {
      const settles = tried.lastAt + rung.escalateAfterMs;
      if (now < settles) return result(idle('the outcome of the last attempt', settles), action, placing(action));
      continue;
    }
    if (allowed.kind === 'human') return result(idle(), action, allowed.needsHuman);
    if (!flags.enabled || (rung.tier === 'repair' && !flags.autoRepair)) {
      const byHand = heldInput && action === 'rebuild-laptop' ? REBUILD_RUNNING_BY_HAND : BY_HAND[action];
      return result(idle(), action, `${TIER_OFF[!flags.enabled ? 'retry' : 'repair']} ${byHand}`);
    }
    if (observed.busy) return result(idle(BUSY[observed.busy]), action, placing(action));
    if (allowed.kind === 'wait') return result(idle(allowed.waitingFor, allowed.at), action);
    const at = Math.max(clock.since + rung.dwellMs, tried.count ? tried.lastAt + backoff(rung, tried.count) : 0);
    return result(
      { action, at, preconditions: allowed.preconditions ?? [], ...(allowed.uncounted ? { uncounted: true } : {}) },
      action,
      placing(action)
    );
  }
  // Every rung is used or does not apply. The ladder does not end here: it starts again, and says when.
  const again = ladderRestartAt(history, policy);
  return result(
    again === undefined
      ? idle()
      : idle(`the next round of repair steps, which starts at ${when(again)}: this round's did not help`, again),
    path.at(-1)
  );
}

// ─── History ──────────────────────────────────────────────────────────────────

/**
 * Carry the history across one observation. A problem keeps its `since` while its detail is unchanged, including
 * across the moments it reads as busy or starting (a retry in flight). Attempt counts end with the episode, after
 * the employee has stayed healthy or once the owner has stopped them, and with the round: `ladderRestartMs` after
 * the newest attempt they are cleared and the ladder starts again (`ladderRestartAt`). This is the one place that
 * rule lives, so it holds for every path. The record of the day's rebuilds is never cleared by it.
 *
 * Two clocks count unbroken runs of observations and nothing else. `transitSince` counts the run of one starting or
 * between-states condition: a start that follows a plan move, a start-up screen or the wait for the office's own
 * restart begins its own run, so it is never called stalled for the time those took. `watchSince` counts the run
 * of one problem. Both end with any other observation, and neither survives an office start.
 */
export function rollSupervisorHistory(
  history: SupervisorHistory,
  seen: Pick<SupervisorClassification, 'condition' | 'fingerprint'> & {
    readonly code?: string;
    /** What an idle pane said of work left running; absent when no idle pane was read. See `sightEmployee`. */
    readonly background?: boolean;
  },
  now: number,
  policy: SupervisorPolicy = SUPERVISOR_POLICY
): SupervisorHistory {
  const rebuilds = history.rebuilds.filter((at) => now - at < DAY),
    // What every branch below carries on: the last step, and for a day the driver's office-wide mark.
    last = {
      ...(history.lastAction ? { lastAction: history.lastAction } : {}),
      ...(history.occupiedRebuildAt !== undefined && now - history.occupiedRebuildAt < DAY
        ? { occupiedRebuildAt: history.occupiedRebuildAt }
        : {}),
    },
    again = ladderRestartAt(history, policy),
    attempts = again !== undefined && now >= again ? {} : history.attempts;
  if (seen.condition === 'owner-stopped') return { fingerprint: '', since: now, attempts: {}, rebuilds, ...last };
  if (seen.condition === 'healthy') {
    const healthySince = history.healthySince ?? now;
    return now - healthySince >= policy.healthyResetMs
      ? { fingerprint: '', since: healthySince, healthySince, attempts: {}, rebuilds, ...last }
      : {
          fingerprint: history.fingerprint,
          since: history.since,
          healthySince,
          attempts,
          rebuilds,
          ...last,
        };
  }
  // Work left running keeps its first sighting while nothing says it has finished: a turn in progress and a pane
  // that is not read say nothing either way. An idle pane that shows none ends it.
  const leftSince =
    seen.background === true
      ? (history.backgroundSince ?? now)
      : seen.background === false
        ? undefined
        : history.backgroundSince;
  const kept = { attempts, rebuilds, ...last, ...(leftSince === undefined ? {} : { backgroundSince: leftSince }) };
  // In transit (starting, moving): the problem being worked on, if any, keeps its clock.
  if (seen.fingerprint === '') {
    const transitOf = transitKey(seen),
      running = history.transitOf === transitOf && history.transitSince !== undefined;
    return {
      fingerprint: history.fingerprint,
      since: history.since,
      transitSince: running ? history.transitSince : now,
      transitOf,
      // A held plan move that is being continued is still that move being watched: its own flight does not break
      // the run. Every other problem's run ends here, as it always did.
      ...(history.watchSince !== undefined && seen.condition === 'move-in-progress' && ofMove(history.fingerprint)
        ? { watchSince: history.watchSince }
        : {}),
      ...kept,
    };
  }
  const same = seen.fingerprint === history.fingerprint;
  return {
    fingerprint: seen.fingerprint,
    since: same ? history.since : now,
    watchSince: same ? (history.watchSince ?? now) : now,
    ...kept,
    attempts: moveAttemptsAfter(history.fingerprint, seen.fingerprint, attempts),
  };
}

/**
 * The attempts of the plan move steps, as the next problem finds them.
 *
 * They are counted for one move. Every other step is counted for the employee and the episode, because it is the
 * same laptop that is repaired again; a second move is another move, with its own journal and its own cause. So
 * when the problem being worked on is no longer the move those attempts were made for, they are dropped: the next
 * move starts with all its continues and both its abandons, and so does the one that is left when the older of two
 * open moves has been closed.
 *
 * When the office has just seen the pool come back under a held move, every continue counted for that move was
 * made before the pool worked again. They are marked like the continues of an earlier office process, so the move
 * is closed only after a continue made with a pool that works has come back (`abandonMoveGate`).
 */
function moveAttemptsAfter(
  before: string,
  seen: string,
  attempts: SupervisorHistory['attempts']
): SupervisorHistory['attempts'] {
  const move = ofMove(before);
  if (move === undefined) return attempts;
  if (move !== ofMove(seen)) {
    const { 'continue-move': _continued, 'abandon-move': _abandoned, ...others } = attempts;
    return others;
  }
  const tried = attempts['continue-move'];
  if (!tried || tried.earlier || before !== `move:${move}:pool-down` || seen === before) return attempts;
  return { ...attempts, 'continue-move': { ...tried, earlier: true } };
}

/** The plan move a problem's detail names, when the problem is a held plan move. */
function ofMove(fingerprint: string): string | undefined {
  return fingerprint.startsWith('move:') ? fingerprint.split(':')[1] : undefined;
}

/**
 * The starting or between-states condition a run of `transitSince` counts. The wait for the office's own restart is
 * a state of its own: it is not the laptop that is starting.
 */
function transitKey(seen: { readonly condition: SupervisorCondition; readonly code?: string }): string {
  return seen.code === RUNTIME_CHANGED ? `${seen.condition}:office-restart` : seen.condition;
}

/**
 * Since when this office process has watched the current problem without a break. Every wait that ends in a laptop
 * being discarded is measured from here: the thirty minutes of an unrecognized code, the fifteen of a laptop that
 * cannot be read and the two hours of a pane that cannot be read. Work left running has its own (`backgroundSince`). A history that
 * was never rolled has no such clock, and then the problem's own start is all there is.
 */
function watchedSince(history: SupervisorHistory): number {
  return history.watchSince ?? history.since;
}

/**
 * A history as an office that has just started may use it. What paces the ladder is kept, so a restart cannot
 * repeat a step for free: the problem and when it was first seen, the attempts, the day's rebuilds and the last
 * step. The clocks that count how long this office has WATCHED a state are dropped, and each starts again at the
 * first observation of that state: while the office was down it watched nothing and tried nothing, and for a
 * minute after every start each employee reads as starting while their terminal is attached again. Without this a
 * bound could be met at the first look after a restart, and a laptop be rebuilt that the office had not tried to
 * read. The healthy clock is dropped for the same reason: ten healthy minutes are ten minutes that were seen.
 *
 * One attempt is given back: see `continueGivenBack`. A step that was issued and never settled is settled here:
 * see `settleInterrupted`.
 */
export function resumeSupervisorHistory(
  history: SupervisorHistory,
  policy: SupervisorPolicy = SUPERVISOR_POLICY
): SupervisorHistory {
  const {
    transitSince: _transitSince,
    transitOf: _transitOf,
    watchSince: _watchSince,
    healthySince: _healthySince,
    backgroundSince: _backgroundSince,
    ...kept
  } = history;
  // An interrupted step is settled first. Only then are the continues of a held move marked as an earlier
  // process's: settling clears that mark for a step that came back, and an interrupted one did not come back.
  return continuesOfEarlierProcess(continueGivenBack(settleInterrupted(kept), policy));
}

/**
 * The continues counted for a held plan move were made by the office process that has just ended. The new process
 * may close the move only after a continue of its own has come back (`abandonMoveGate`), so they are marked.
 */
function continuesOfEarlierProcess(history: SupervisorHistory): SupervisorHistory {
  const tried = history.attempts['continue-move'];
  if (!ofMove(history.fingerprint) || !tried || tried.earlier) return history;
  return { ...history, attempts: { ...history.attempts, 'continue-move': { ...tried, earlier: true } } };
}

/** Said of a step whose outcome the office process that issued it did not live to record. */
export const INTERRUPTED_BY_RESTART = 'interrupted by an office restart';

/**
 * A step is recorded as issued before its effect and settled when it returns. An office that stops in between
 * leaves it issued, and no later process would ever settle it: every rule that reads how the last step ended would
 * wait for an outcome that cannot come. The new process cannot know how far the step got, so it is settled as
 * failed, with the attempt still spent. A rebuild is the one step whose effect is rationed by the day, so an
 * interrupted one is counted as carried out: the limit must not be passed because the office fell over.
 */
function settleInterrupted(history: SupervisorHistory, detail = INTERRUPTED_BY_RESTART): SupervisorHistory {
  const last = history.lastAction;
  if (last?.outcome !== 'issued') return history;
  const settled = settleSupervisorAttempt(history, 'failed', detail);
  return last.action === 'rebuild-laptop' && !last.uncounted
    ? { ...settled, rebuilds: [...settled.rebuilds, last.at].slice(-8) }
    : settled;
}

/** Said of a step that had not returned when its time was up (`settleUnreturnedSupervisorAttempt`). */
export const UNRETURNED_STEP = 'did not return in time; taken as interrupted';

/**
 * A step that has not returned long after any healthy one would have is settled the way an office restart settles
 * one it cut off: as failed, with the attempt spent, and a rebuild counted as carried out. The ladder goes on from
 * there instead of waiting for an outcome that may never come. The step itself is not stopped, and whatever it
 * still does is decided by its own service, which runs one operation per employee at a time.
 */
export function settleUnreturnedSupervisorAttempt(history: SupervisorHistory): SupervisorHistory {
  return settleInterrupted(history, UNRETURNED_STEP);
}

/**
 * A held plan move whose continues an earlier office process used up gets one of them back at an office start.
 *
 * The time before a move is abandoned is counted from when its error was first seen, across restarts. Without this,
 * a move whose continues were used before the restart would be abandoned at the new process's first look, although
 * a restart puts right some of what stops a move: it attaches every terminal again and reads the laptop
 * configuration afresh. So the new process continues the move once itself, watches that, and only then may close
 * it. It is one attempt, given back at most once in a round (`resumed`, which ends with the round's counts), so an
 * office that keeps restarting cannot continue a move for ever. From its second start in a round on, nothing is
 * given back and nothing is closed either: the move waits for the next round, which continues it first. A continue
 * repeats no paid step, whoever asks for it.
 */
function continueGivenBack(history: SupervisorHistory, policy: SupervisorPolicy): SupervisorHistory {
  const tried = history.attempts['continue-move'],
    max = policy.ladder['continue-move'].maxAttempts;
  if (!ofMove(history.fingerprint) || !tried || tried.resumed || tried.count < max || max < 1) return history;
  return {
    ...history,
    attempts: { ...history.attempts, 'continue-move': { count: max - 1, lastAt: tried.lastAt, resumed: true } },
  };
}

/** Count one attempt, before its effect: a throw or an office restart in the middle has still spent it. */
export function issueSupervisorAttempt(
  history: SupervisorHistory,
  action: SupervisorAction,
  at: number,
  /** `SupervisorNextStep.uncounted` of the step that is issued. */
  uncounted = false
): SupervisorHistory {
  const before = history.attempts[action]?.count ?? 0;
  return {
    ...history,
    attempts: { ...history.attempts, [action]: { ...history.attempts[action], count: before + 1, lastAt: at } },
    lastAction: {
      action,
      at,
      outcome: 'issued',
      ...(uncounted && action === 'rebuild-laptop' ? { uncounted: true as const } : {}),
    },
  };
}

/**
 * A new round of repair steps, begun early. The shared pool is back after it was stopped: whatever was tried while
 * it was stopped, or before the office had seen that it was, says nothing about now, so no employee waits out the
 * rest of a round for it. Exactly what the end of a round does (`rollSupervisorHistory`): the attempt counts are
 * cleared, and the record of the day's rebuilds is kept.
 */
export function newSupervisorRound(history: SupervisorHistory): SupervisorHistory {
  return Object.keys(history.attempts).length ? { ...history, attempts: {} } : history;
}

/** Record how the last issued attempt ended. A `busy` attempt tried nothing and is given back; its time is kept. */
export function settleSupervisorAttempt(
  history: SupervisorHistory,
  outcome: Exclude<SupervisorOutcome, 'issued'>,
  detail?: string
): SupervisorHistory {
  const last = history.lastAction;
  if (!last || last.outcome !== 'issued') return history;
  const spent = history.attempts[last.action] ?? { count: 1, lastAt: last.at };
  // An attempt of this office process came back with an answer: the count is no longer only an earlier one's.
  const { earlier: _earlier, ...here } = spent;
  return {
    ...history,
    attempts:
      outcome === 'busy'
        ? { ...history.attempts, [last.action]: { ...spent, count: Math.max(0, spent.count - 1) } }
        : spent.earlier
          ? { ...history.attempts, [last.action]: here }
          : history.attempts,
    rebuilds:
      last.action === 'rebuild-laptop' && outcome === 'done' && !last.uncounted
        ? [...history.rebuilds, last.at].slice(-8)
        : history.rebuilds,
    lastAction: {
      action: last.action,
      at: last.at,
      outcome,
      ...(detail ? { detail: clip(detail, 300) } : {}),
      ...(last.uncounted ? { uncounted: true as const } : {}),
    },
  };
}

/** Both steps at once, for an attempt whose outcome is already known. */
export function recordSupervisorAttempt(
  history: SupervisorHistory,
  action: SupervisorAction,
  at: number,
  outcome: Exclude<SupervisorOutcome, 'issued'>,
  detail?: string
): SupervisorHistory {
  return settleSupervisorAttempt(issueSupervisorAttempt(history, action, at), outcome, detail);
}
