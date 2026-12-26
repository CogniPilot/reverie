/** Standalone worker client entry. No web server, host broker or startup script. */
import { Command } from 'commander';
const program = new Command().name('reverie');
/** The office's own client ran in place of this one (worker-client-follow.ts) and ended with this status. */
let followed: number | undefined;
if (!['worker-client', 'worker-callback'].includes(process.argv[2] ?? '')) {
  const { followOfficeClient, liveFollowDeps } = await import('./worker-client-follow.js');
  followed = await followOfficeClient(liveFollowDeps());
  const [{ registerAgentCommands }, { registerBoardCommands }, { explainMissingCommands }] = await Promise.all([
    import('./cli-agent.js'),
    import('./cli-board.js'),
    import('./cli-agent-api.js'),
  ]);
  registerAgentCommands(program);
  registerBoardCommands(program);
  explainMissingCommands(program);
}
if (followed === undefined) await program.parseAsync(process.argv);
else process.exitCode = followed;
