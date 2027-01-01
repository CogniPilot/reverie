/**
 * Unit tests for the Docker launch and teardown builders in tmux-manager.ts
 * (mirror of test/remote-ssh-options.test.ts). Pure string assertions: the
 * escaping must survive bash -c -> docker exec -> sh -lc -> tmux.
 */
import { describe, it, expect } from 'vitest';
import {
  buildDockerLaunchCommand,
  buildDockerStopCommand,
  buildDockerRemoveCommand,
  type DockerLaunchOptions,
} from '../src/tmux-manager.js';
import { nativeOffice } from '../src/owner-auth/native-module.js';
import { DEFAULT_AGENT_IMAGE, toSessionDocker, type DockerCreateContext } from '../src/docker-hosts.js';
import type { DockerCase, DockerHost, SessionMode } from '../src/types.js';

// The exact adopt-guard the in-container Reverie would use to discover its own sessions.
const SAFE_MUX_NAME_PATTERN = /^reverie-[a-f0-9-]+$/;

const HOST: DockerHost = { id: 'local', label: 'Local', image: DEFAULT_AGENT_IMAGE };
const CASE: DockerCase = {
  name: 'myproj',
  type: 'docker',
  hostId: 'local',
  hostWorkspacePath: '/home/arkon/cases/myproj',
};

function launchOpts(overrides: Partial<DockerLaunchOptions> = {}): DockerLaunchOptions {
  const docker = overrides.docker ?? toSessionDocker(HOST, CASE);
  const createContext: DockerCreateContext = {
    docker,
    sessionId: '1a2b3c4d5e6f',
    instance: '',
    userArgs: ['--user', '1000:0'],
    credentialMounts: [{ src: '/home/arkon/.claude', dst: '/home/agent/.claude' }],
    extraMounts: [],
    envCreate: { HOME: '/home/agent', REVERIE_API_URL: 'https://host.docker.internal:3000' },
    addHostGateway: true,
    gatewayAlias: 'host.docker.internal',
  };
  return {
    mode: 'claude',
    docker,
    sessionId: '1a2b3c4d5e6f',
    createContext,
    execEnv: { TERM: 'xterm-256color', REVERIE_SESSION_ID: '1a2b3c4d', REVERIE_MUX: '1' },
    execEnvNames: [],
    ...overrides,
  };
}

describe('in-container tmux name', () => {
  it('is stable from the first 8 chars of the sessionId', () => {
    expect(nativeOffice().officeDockerPaneBinding('1a2b3c4d5e6f', false).target).toBe('reverie-dkr-1a2b3c4d');
  });
  it('deliberately FAILS the in-container adopt guard', () => {
    // 'k'/'r' are not hex, so an in-container Reverie never adopts our session
    expect(SAFE_MUX_NAME_PATTERN.test(nativeOffice().officeDockerPaneBinding('1a2b3c4d5e6f', false).target)).toBe(false);
  });
});

describe('buildDockerLaunchCommand', () => {
  it('image-check precedes ensure precedes start precedes exec', () => {
    const cmd = buildDockerLaunchCommand(launchOpts());
    const iImage = cmd.indexOf('docker image inspect');
    const iEnsure = cmd.indexOf('docker inspect');
    const iStart = cmd.indexOf('docker start');
    const iExec = cmd.indexOf('exec docker exec -it');
    expect(iImage).toBeGreaterThanOrEqual(0);
    expect(iImage).toBeLessThan(iEnsure);
    expect(iEnsure).toBeLessThan(iStart);
    expect(iStart).toBeLessThan(iExec);
  });

  it('ensures the container idempotently (inspect-or-create) with --pull=never', () => {
    const cmd = buildDockerLaunchCommand(launchOpts());
    expect(cmd).toContain("docker inspect 'reverie-case-myproj' >/dev/null 2>&1 || docker create");
    expect(cmd).toContain('--pull=never');
    expect(cmd).toContain("docker start 'reverie-case-myproj'");
  });

  it('avoids eager create expansion, tolerates a concurrent creator, and preserves real failures in compatibility mode', () => {
    const opts = launchOpts();
    opts.createContext.disableSwapLimit = true;
    const cmd = buildDockerLaunchCommand(opts);
    // No command substitution or shell variables: either could expand eagerly
    // before the inspect side of || short-circuits in a nested launch shell.
    expect(cmd).not.toContain('$(');
    expect(cmd).not.toContain('reverie_create_output');
    expect(cmd).toContain('if docker create');
    expect(cmd).toContain("'/tmp/reverie-create-1a2b3c4d5e6f.log'");
    // If another session created the case between inspect and create, re-inspect
    // succeeds and the losing creator continues without printing the conflict.
    expect(cmd).toContain("elif docker inspect 'reverie-case-myproj' >/dev/null 2>&1; then rm -f");
    expect(cmd).toContain('Your kernel does not support swap limit capabilities');
    expect(cmd).toContain('else sed');
    expect(cmd).toContain('>&2; rm -f');
    expect(cmd).toContain('; false; fi;');
    expect(cmd).not.toContain('--memory-swap');
  });

  it('execs a TTY into the durable in-container tmux', () => {
    const cmd = buildDockerLaunchCommand(launchOpts());
    expect(cmd).toContain("exec docker exec -it --workdir '/home/arkon/cases/myproj'");
    expect(cmd).toContain('tmux -L reverie-docker setenv -g REVERIE_SESSION_ID');
    expect(cmd).toContain('new-session -A -s reverie-dkr-1a2b3c4d');
    expect(cmd).toContain("sh -lc '");
  });

  it('keeps the normal share separate from the borrowing ceiling through the complete launch chain', () => {
    const opts = launchOpts();
    opts.docker.resources = { memory: '32g', memoryReservation: '1536m', memorySwap: '48g' };
    opts.createContext.docker = opts.docker;
    const cmd = buildDockerLaunchCommand(opts);
    expect(cmd).toContain('--memory 32g --memory-reservation 1536m --memory-swap 48g');
    expect(cmd.indexOf('--memory-reservation')).toBeLessThan(cmd.indexOf('docker start'));
    expect(cmd.indexOf('{{.HostConfig.MemoryReservation}}')).toBeGreaterThan(cmd.indexOf('docker create'));
    expect(cmd.indexOf('{{.HostConfig.MemoryReservation}}')).toBeLessThan(cmd.indexOf('docker start'));
    expect(cmd).not.toContain('--oom-kill-disable');
  });

  it('selects the deterministic existing transcript before execution in the container', () => {
    const cmd = buildDockerLaunchCommand(launchOpts());
    expect(cmd).toContain('claude --dangerously-skip-permissions --session-id 1a2b3c4d5e6f');
    expect(cmd).toContain('claude --dangerously-skip-permissions --resume 1a2b3c4d5e6f');
    expect(cmd).toContain('exec reverie-backend --claude-launch');
    expect(cmd).not.toContain('--session-id 1a2b3c4d5e6f || claude');
    expect(cmd).not.toContain('exec claude');
  });

  it('keeps an explicit resume candidate ahead of the fresh SID metadata check', () => {
    const withResume = buildDockerLaunchCommand(launchOpts({ resumeSessionId: 'abc-123-def' }));
    expect(withResume).toContain('claude --dangerously-skip-permissions --resume abc-123-def');
    expect(withResume).toContain('claude --dangerously-skip-permissions --session-id 1a2b3c4d5e6f');
    expect(withResume).not.toContain('--resume abc-123-def || claude');
    expect(withResume.indexOf('--resume abc-123-def')).toBeLessThan(withResume.indexOf('--resume 1a2b3c4d5e6f'));
  });

  it('uses codex resume syntax and drops an unsafe resume id', () => {
    const codex = buildDockerLaunchCommand(
      launchOpts({ mode: 'codex' as SessionMode, resumeSessionId: '01H-codex-id' })
    );
    expect(codex).toContain('exec codex resume 01H-codex-id');
    const unsafe = buildDockerLaunchCommand(launchOpts({ resumeSessionId: 'x; rm -rf /' }));
    expect(unsafe).not.toContain('x; rm'); // unsafe id dropped entirely
    expect(unsafe).not.toContain('rm -rf');
    // falls back to the deterministic fresh-launch chain on the session's own id
    expect(unsafe).toContain('--session-id 1a2b3c4d5e6f');
  });

  it('forwards codex/gemini keys NAME-ONLY (no value in argv)', () => {
    const codex = buildDockerLaunchCommand(
      launchOpts({ mode: 'codex' as SessionMode, execEnvNames: ['OPENAI_API_KEY', 'CODEX_API_KEY'] })
    );
    expect(codex).toContain("--env 'OPENAI_API_KEY'");
    expect(codex).toContain("--env 'CODEX_API_KEY'");
    expect(codex).not.toContain('OPENAI_API_KEY='); // never a value
  });

  it('primes REVERIE_SESSION_ID / REVERIE_MUX at exec time', () => {
    const cmd = buildDockerLaunchCommand(launchOpts());
    expect(cmd).toContain("--env 'REVERIE_SESSION_ID=1a2b3c4d'");
    expect(cmd).toContain("--env 'REVERIE_MUX=1'");
  });

  it('keeps a workspace path with spaces a single token through every layer', () => {
    const docker = toSessionDocker(HOST, { ...CASE, hostWorkspacePath: '/home/arkon/my cases/proj' });
    const cmd = buildDockerLaunchCommand(launchOpts({ docker }));
    // workdir single-quoted at the docker exec layer
    expect(cmd).toContain("--workdir '/home/arkon/my cases/proj'");
    // and the cd inside the (nested-escaped) paneCommand still references the spaced path
    expect(cmd).toContain('/home/arkon/my cases/proj');
  });

  it('honors a per-host command override (exec stripped for the session-id chain)', () => {
    const docker = { ...toSessionDocker(HOST, CASE), commands: { claude: 'exec claude --model opus' } };
    const cmd = buildDockerLaunchCommand(launchOpts({ docker }));
    expect(cmd).toContain('claude --model opus --session-id 1a2b3c4d5e6f');
    const shellOverride = { ...toSessionDocker(HOST, CASE), commands: { shell: 'exec zsh -l' } };
    const shellCmd = buildDockerLaunchCommand(launchOpts({ mode: 'shell' as SessionMode, docker: shellOverride }));
    expect(shellCmd).toContain('exec zsh -l'); // non-claude overrides keep their exec
  });

  it('seeds writable config (guarded copies, mkdir -p parent) from the read-only seed mounts', () => {
    const cmd = buildDockerLaunchCommand(
      launchOpts({
        seedCopies: [
          { from: '/home/agent/.reverie/claude.seed.json', to: '/home/agent/.claude.json' },
          { from: '/home/agent/.reverie/claude-creds.seed.json', to: '/home/agent/.claude/.credentials.json' },
          // whole-dir credential seed → cp -a
          { from: '/home/agent/.reverie/cred-seeds/.gemini', to: '/home/agent/.gemini', recursive: true },
        ],
      })
    );
    // Each copy mkdir -p's its parent then is guarded so a reconnect never clobbers config.
    expect(cmd).toContain(
      'mkdir -p /home/agent 2>/dev/null; [ -e /home/agent/.claude.json ] || cp /home/agent/.reverie/claude.seed.json /home/agent/.claude.json'
    );
    expect(cmd).toContain(
      'mkdir -p /home/agent/.claude 2>/dev/null; [ -e /home/agent/.claude/.credentials.json ] || cp /home/agent/.reverie/claude-creds.seed.json /home/agent/.claude/.credentials.json'
    );
    // recursive whole-dir seed uses cp -a
    expect(cmd).toContain(
      '[ -e /home/agent/.gemini ] || cp -a /home/agent/.reverie/cred-seeds/.gemini /home/agent/.gemini'
    );
    expect(cmd.indexOf('.claude.json')).toBeLessThan(cmd.indexOf('tmux -L reverie-docker'));
  });

  it('omits the seed-copy step when there are no seedCopies', () => {
    const cmd = buildDockerLaunchCommand(launchOpts());
    expect(cmd).not.toContain('claude.seed.json');
  });
});

describe('in-container pane identity', () => {
  it('uses one key per new launch and reuses it only on a reconnect', () => {
    const key = (program: string) => /REVERIE_DOCKER_PANE_KEY=([a-f0-9]{32})/.exec(program)?.[1];
    const first = buildDockerLaunchCommand(launchOpts());
    const original = key(first);
    expect(original).toHaveLength(32);
    expect(key(buildDockerLaunchCommand(launchOpts()))).not.toBe(original);
    expect(buildDockerLaunchCommand(launchOpts({ paneKey: original }))).toBe(first);
    expect(first).toContain('=reverie-dkr-1a2b3c4d:');
    expect(first).toContain('-poqF');
    expect(first).toContain('@reverie_docker_pane');
    expect(first).toContain('#{REVERIE_DOCKER_PANE_KEY}:#{session_name}:#{session_id}:#{pane_id}:#{pane_pid}');
    expect(first.indexOf('@reverie_docker_pane')).toBeGreaterThan(first.indexOf('new-session -A'));
    expect(first).not.toMatch(/kill-session|docker stop|docker rm/);
  });

  it('rejects a malformed receipt or a nonliteral session name', () => {
    expect(() => buildDockerLaunchCommand(launchOpts({ paneKey: 'old' }))).toThrow();
    expect(() => buildDockerLaunchCommand(launchOpts({ sessionId: 'name:other' }))).toThrow();
  });
});

describe('explicit teardown commands', () => {
  it('stop and remove target the whole container', () => {
    const docker = toSessionDocker(HOST, CASE);
    expect(buildDockerStopCommand(docker)).toBe("docker stop -t 10 'reverie-case-myproj'");
    expect(buildDockerRemoveCommand(docker)).toBe("docker rm -f 'reverie-case-myproj'");
  });

  it('uses the podman engine prefix when configured', () => {
    const docker = toSessionDocker({ ...HOST, engine: 'podman' }, CASE);
    expect(buildDockerStopCommand(docker)).toBe("podman stop -t 10 'reverie-case-myproj'");
  });
});
