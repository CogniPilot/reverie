import { spawn, type ChildProcess } from 'node:child_process';
import { once } from 'node:events';

type Role = 'member' | 'incidental' | 'managed' | 'stalled' | 'observed';

// A disposable Node child with no inherited credentials or provider programs.
// The name and binding exercise the real native census. Closing the parent's
// input pipe also ends the child if the test runner itself goes away.
export async function withSubagentProcesses(
  session: string,
  roles: Role[],
  run: (children: ChildProcess[]) => Promise<void>,
): Promise<void> {
  const children: ChildProcess[] = [];
  const exits: Promise<unknown>[] = [];
  try {
    for (const role of roles) {
      const program = [
        "process.stdin.resume();",
        role === 'stalled' ? "process.on('SIGTERM', () => {});" : '',
        role === 'observed' ? "process.on('SIGTERM', () => process.stdout.write('term'));" : '',
        "process.stdout.write('ready');",
      ].join('\n');
      const child = spawn(process.execPath, ['-e', program], {
        argv0: 'claude',
        env: {
          [role === 'incidental' ? 'UNRELATED' : 'PARENT']: session,
          REVERIE_MUX: role === 'managed' ? '1' : '0',
        },
        stdio: ['pipe', 'pipe', 'ignore'],
      });
      children.push(child);
      const exit = once(child, 'exit');
      exits.push(exit);
      await Promise.race([
        once(child.stdout, 'data'),
        exit.then(() => { throw Error('Fixture process exited before readiness'); }),
      ]);
    }
    await run(children);
  } finally {
    for (const child of children) {
      if (child.exitCode === null && child.signalCode === null) child.kill('SIGKILL');
    }
    await Promise.allSettled(exits);
  }
}
