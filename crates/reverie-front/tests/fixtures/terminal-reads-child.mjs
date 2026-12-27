// The console's side of the entry gate for synchronous terminal reads
// (src/terminal_lane/reads/tests.rs).
//
// It reads the owner's state 2,000 times a second and times each read, two ways: from the
// published state file on descriptor 8, as the console reads owner memory, and by asking on
// the read lane on descriptor 7 with a blocking write and read. The first two phases drain the
// stream channel (descriptor 3) as fast as the front fills it. The last two stop reading the
// channel, so the front's writer is stuck behind a full socket throughout. The measurements go
// back to the front as one JSON line on the stream channel.
import { readSync, writeSync } from 'node:fs';
import { Socket } from 'node:net';
import { setTimeout as sleep } from 'node:timers/promises';

const READS = 7;
const STATE = 8;
const HEADER = 24;
const SLOTS = [4096, 4096 + 16 * 1024 * 1024];
const MARK = Buffer.from('7265766572696531', 'hex');
const RATE = 2000;
const SECONDS = Number(process.env.REVERIE_READ_LANE_SECONDS ?? 10);
for (const flag of ['REVERIE_FRONT_TERMINAL_READS', 'REVERIE_FRONT_TERMINAL_STATE'])
  if (process.env[flag] !== '1') throw Error(`${flag} was not given`);

const channel = new Socket({ fd: 3, readable: true, writable: true });
let streamBytes = 0;
channel.on('data', (chunk) => {
  streamBytes += chunk.length;
});

function readExactly(size) {
  const buffer = Buffer.allocUnsafe(size);
  for (let offset = 0; offset < size; ) {
    const count = readSync(READS, buffer, offset, size - offset, null);
    if (count === 0) throw Error('The read lane closed');
    offset += count;
  }
  return buffer;
}

let nextId = 1;
/** One read on the lane, as the console makes it: nothing else runs here until the answer has arrived. */
function ask() {
  const id = nextId++;
  const body = Buffer.from(JSON.stringify({ version: 1, id, op: 'status' }));
  const frame = Buffer.allocUnsafe(4 + body.length);
  frame.writeUInt32BE(body.length);
  body.copy(frame, 4);
  for (let offset = 0; offset < frame.length; ) offset += writeSync(READS, frame, offset, frame.length - offset);
  const answer = JSON.parse(readExactly(readExactly(4).readUInt32BE()).toString('utf8'));
  if (answer.version !== 1 || answer.id !== id || answer.reply?.status?.sampling !== 500)
    throw Error(`Unexpected answer: ${JSON.stringify(answer)}`);
  return answer.generation;
}

const header = Buffer.alloc(HEADER);
const again = Buffer.alloc(HEADER);
let decoded;
let decodes = 0;
/** One read of the published state: the header, and the document it names when this header is new. */
function published() {
  for (let attempt = 0; attempt < 64; attempt++) {
    if (readSync(STATE, header, 0, HEADER, 0) !== HEADER || !header.subarray(16).equals(MARK)) continue;
    if (decoded && header.subarray(0, 8).equals(decoded.sequence)) return decoded.state.generation;
    const length = header.readUInt32BE(8);
    const document = Buffer.allocUnsafe(length);
    if (readSync(STATE, document, 0, length, SLOTS[header.readUInt32BE(12)]) !== length) continue;
    if (readSync(STATE, again, 0, HEADER, 0) !== HEADER || !again.equals(header)) continue;
    const state = JSON.parse(document.toString('utf8'));
    if (state.version !== 1 || state.sampling !== 500) throw Error(`Unexpected state: ${document}`);
    decoded = { sequence: Buffer.from(header.subarray(0, 8)), state };
    decodes++;
    return state.generation;
  }
  throw Error('The published state did not settle');
}

async function phase(read) {
  const total = RATE * SECONDS;
  const latencies = new Float64Array(total);
  const stream = streamBytes;
  const decodedBefore = decodes;
  const began = process.hrtime.bigint();
  let made = 0;
  let generation = 0;
  await new Promise((resolve) => {
    const tick = () => {
      // Every read that is due by now. Between ticks the event loop serves the stream channel.
      const due = Math.min(total, Math.floor((Number(process.hrtime.bigint() - began) * RATE) / 1e9) + 1);
      while (made < due) {
        const asked = process.hrtime.bigint();
        const seen = read();
        latencies[made++] = Number(process.hrtime.bigint() - asked) / 1000;
        if (seen < generation) throw Error(`The owner went back from generation ${generation} to ${seen}`);
        generation = seen;
      }
      if (made < total) setImmediate(tick);
      else resolve();
    };
    tick();
  });
  const seconds = Number(process.hrtime.bigint() - began) / 1e9;
  latencies.sort();
  const at = (fraction) => latencies[Math.min(total - 1, Math.ceil(total * fraction) - 1)];
  return {
    requests: total,
    perSecond: total / seconds,
    streamBytes: streamBytes - stream,
    decodes: decodes - decodedBefore,
    p50: at(0.5),
    p95: at(0.95),
    p99: at(0.99),
    p999: at(0.999),
    max: latencies[total - 1],
    overOneSecond: latencies.filter((us) => us > 1_000_000).length,
  };
}

for (let warm = 0; warm < 200; warm++) {
  ask();
  published();
}
const stateFlowing = await phase(published);
const laneFlowing = await phase(ask);
channel.pause();
// What the kernel already handed over is delivered now; after that the channel only fills.
await sleep(500);
const stateBlocked = await phase(published);
const laneBlocked = await phase(ask);
channel.write(`${JSON.stringify({ stateFlowing, laneFlowing, stateBlocked, laneBlocked })}\n`);
