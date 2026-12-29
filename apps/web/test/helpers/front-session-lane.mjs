/**
 * The front's session lane for a server that runs in the test's own process, as a worker thread.
 *
 * The server calls the lane synchronously: it writes a request and blocks until the reply has arrived, as it does on
 * the blocking descriptor the front's own child inherits. A test process has no such descriptor, and its main thread
 * cannot both block and read a socket. So this thread owns the socket (the relay child connects the front's fd 4 to
 * it), and the main thread waits on shared memory: `state[0]` is the number of reply bytes ready in `bytes`, 0 for
 * none yet and -1 once the lane has closed. The main thread posts request bytes here, and posts `taken` when it has
 * copied a reply out. See sessionWire in test/helpers/front.ts.
 */
import { createServer } from 'node:net';
import { parentPort, workerData } from 'node:worker_threads';

const state = new Int32Array(workerData.shared, 0, 1);
const bytes = new Uint8Array(workerData.shared, Int32Array.BYTES_PER_ELEMENT);
const queued = [];
let socket;
let offered = false;

/** Offer the next waiting reply bytes to the main thread, once it has taken the last offer. */
function offer() {
  if (offered || queued.length === 0) return;
  const chunk = queued[0];
  const size = Math.min(chunk.length, bytes.length);
  bytes.set(chunk.subarray(0, size));
  if (size === chunk.length) queued.shift();
  else queued[0] = chunk.subarray(size);
  offered = true;
  Atomics.store(state, 0, size);
  Atomics.notify(state, 0);
}

function closed() {
  Atomics.store(state, 0, -1);
  Atomics.notify(state, 0);
}

const server = createServer((connection) => {
  server.close();
  socket = connection;
  connection.on('data', (chunk) => {
    queued.push(chunk);
    offer();
  });
  connection.on('error', closed);
  connection.on('close', closed);
  parentPort.postMessage('connected');
});
server.listen(workerData.path, () => parentPort.postMessage('listening'));

parentPort.on('message', (message) => {
  if (message === 'taken') {
    offered = false;
    offer();
  } else if (message === 'close') {
    socket?.destroy();
    server.close();
  } else if (socket) socket.write(message);
  else closed();
});
