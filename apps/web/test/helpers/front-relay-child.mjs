/**
 * The front's child in a test that keeps the server in the test's own process.
 *
 * The front gives its child five private sockets: the stream channel on fd 3, the session lane on fd 4 and, on
 * Linux, the account lane on fd 5 and the terminal lanes on fd 6 and fd 7. This child serves nothing. It joins each of
 * them, byte for byte, to a Unix socket the test process listens on in the directory named by its one argument, so
 * the server in that process talks to the real front as the front's own child would. The terminal owner's published
 * state on fd 8 is a file, not a socket: this child names it in that directory and the test process opens it. It
 * exits 0 when the stream channel closes, as the server's process does after a clean stop, and the front then exits
 * with it. See test/helpers/front.ts.
 */
import { symlinkSync } from 'node:fs';
import { connect, Socket } from 'node:net';
import { join } from 'node:path';

const directory = process.argv[2];
if (!directory) {
  process.stderr.write('front-relay-child: the socket directory is missing\n');
  process.exit(64);
}

/** Join descriptor `fd` to the test's socket `name`; each side's end and failure reach the other. */
function relay(fd, name, closed) {
  let inherited;
  try {
    inherited = new Socket({ fd, readable: true, writable: true, allowHalfOpen: true });
  } catch {
    return; // The front gave this child no such lane (the account and terminal lanes are Linux only).
  }
  const test = connect({ path: join(directory, name), allowHalfOpen: true });
  inherited.pipe(test);
  test.pipe(inherited);
  const end = () => {
    inherited.destroy();
    test.destroy();
    closed?.();
  };
  for (const side of [inherited, test]) {
    side.on('error', end);
    side.on('close', end);
  }
}

if (process.env.REVERIE_FRONT_TERMINAL_STATE === '1') symlinkSync(`/proc/${process.pid}/fd/8`, join(directory, 'terminal-state'));
relay(3, 'stream', () => process.exit(0));
relay(4, 'sessions');
relay(5, 'mutations');
relay(6, 'terminals');
relay(7, 'terminal-reads');
