import { constants } from 'node:fs';
import { open } from 'node:fs/promises';
import { createConnection } from 'node:net';

const control = '/run/reverie-control';
const reply = 'VERIFIED\n';

export async function pendingEmployeeTrial(
  operation: string | undefined,
  directory = control
): Promise<((proof: ViewerProof) => Promise<void>) | undefined> {
  if (operation === undefined) return undefined;
  if (!/^[a-f0-9]{32}$/.test(operation)) throw Error('Invalid startup employee trial operation');

  const completed = await open(
    `${directory}/viewer-${operation}.ready`,
    constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK
  ).catch((error: NodeJS.ErrnoException) => {
    if (error.code !== 'ENOENT') throw error;
    return undefined;
  });
  if (!completed) return (proof) => confirmEmployeeTrial(directory, operation, proof);
  try {
    const stat = await completed.stat();
    if (!stat.isFile() || stat.uid !== process.geteuid?.() || stat.mode & 0o077 || stat.size > 128) {
      throw Error('Invalid startup employee trial completion');
    }
    const bytes = Buffer.alloc(129);
    const { bytesRead } = await completed.read(bytes);
    const marker: unknown = JSON.parse(bytes.toString('utf8', 0, bytesRead));
    if (
      bytesRead >= bytes.length ||
      !marker ||
      typeof marker !== 'object' ||
      Object.keys(marker).length !== 2 ||
      !('version' in marker && marker.version === 1) ||
      !('operation' in marker && marker.operation === operation)
    ) {
      throw Error('Invalid startup employee trial completion');
    }
    return undefined;
  } finally {
    await completed.close();
  }
}

interface ViewerProof {
  readonly employeeId: string;
  readonly sessionId: string;
  readonly sessionGeneration: number;
  readonly bindingDigest: string;
}

function confirmEmployeeTrial(
  directory: string,
  operation: string,
  { employeeId, sessionId, sessionGeneration, bindingDigest }: ViewerProof
): Promise<void> {
  return new Promise((resolve, reject) => {
    const socket = createConnection({ path: `${directory}/viewer-${operation}.sock` });
    const body = JSON.stringify({ operation, employeeId, sessionId, sessionGeneration, bindingDigest });
    const timer = setTimeout(() => socket.destroy(Error('Startup employee trial acknowledgement timed out')), 5000);
    let answer = '';
    socket.setEncoding('utf8');
    socket.once('connect', () => socket.end(body));
    socket.on('data', (chunk: string) => {
      answer += chunk;
      if (!reply.startsWith(answer)) socket.destroy(Error('Invalid startup employee trial acknowledgement'));
    });
    socket.once('error', reject);
    socket.once('close', () => {
      clearTimeout(timer);
      if (answer === reply) resolve();
      else reject(Error('Startup employee trial was not acknowledged'));
    });
  });
}
