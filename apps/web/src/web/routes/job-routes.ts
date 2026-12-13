/** Cooperative build queue. Only the calling laptop ever sees or runs its command. */
import { availableParallelism } from 'node:os';
import type { FastifyInstance } from 'fastify';
import { z } from 'zod';
import { dockerWorkerIdentityOf } from '../../docker-worker-identity.js';

const id = z.string().uuid();
const request = z.discriminatedUnion('action', [
  z.object({ action: z.literal('status') }).strict(),
  z.object({ action: z.literal('queue'), id, slots: z.number().int().positive() }).strict(),
  z.object({ action: z.literal('renew'), id, pgid: z.number().int().min(2).optional() }).strict(),
  z.object({ action: z.literal('end'), id, code: z.number().int().min(0).max(255) }).strict(),
]);
type Job = { id: string; employee: string; slots: number; binding: string; expires: number;
  admitted: boolean; pgid?: number };
type Receipt = Pick<Job, 'employee' | 'id' | 'slots' | 'pgid'> & {
  event: 'START' | 'END' | 'EXPIRED'; at: number; code?: number;
};

export class JobQueue {
  private jobs = new Map<string, Job>();
  private events: Receipt[] = [];
  constructor(readonly capacity = Math.max(1, availableParallelism() - 2)) {}

  private record(job: Job, event: Receipt['event'], at: number, code?: number) {
    const { id, employee, slots, pgid } = job;
    this.events.push({ id, employee, slots, pgid, event, at, code });
    if (this.events.length > 64) this.events.shift();
  }

  private allocate(now: number) {
    for (const job of this.jobs.values()) {
      if (now >= job.expires) {
        this.record(job, 'EXPIRED', now);
        this.jobs.delete(job.id);
      }
    }
    let remaining = this.capacity;
    for (const job of this.jobs.values()) {
      if (job.slots > remaining) break;
      remaining -= job.slots;
      job.admitted = true;
    }
  }

  update(employee: string, binding: string, input: z.infer<typeof request>, now: number) {
    this.allocate(now);
    if (input.action === 'status') return {
      capacity: this.capacity, events: [...this.events],
      jobs: Array.from(this.jobs.values(), ({ id, employee, slots, admitted, pgid }) => ({ id, employee, slots, admitted, pgid })),
    };
    const { id } = input;
    let job = this.jobs.get(id);
    if (job && (job.binding !== binding || job.employee !== employee)) return;
    if (input.action === 'queue') {
      if (input.slots > this.capacity || (job && job.slots !== input.slots)) return;
      if (!job) {
        if (this.jobs.size >= 128 || [...this.jobs.values()].some(j => j.employee === employee)) return;
        job = { id, employee, binding, slots: input.slots, expires: now + 60000, admitted: false };
        this.jobs.set(id, job);
        this.allocate(now);
      }
    }
    if (!job) return;
    if (input.action === 'end') {
      this.record(job, 'END', now, input.code);
      this.jobs.delete(id);
      this.allocate(now);
      return { id, ended: true };
    }
    if (input.action === 'renew' && input.pgid !== undefined) {
      if (!job.admitted || (job.pgid !== undefined && job.pgid !== input.pgid)) return;
      if (!job.pgid) {
        job.pgid = input.pgid;
        this.record(job, 'START', now);
      }
    }
    job.expires = now + 60000;
    return { id, admitted: job.admitted, slots: job.slots };
  }
}

export function registerJobRoutes(app: FastifyInstance, queue = new JobQueue()): void {
  app.post('/api/company/jobs', async (req, reply) => {
    const worker = dockerWorkerIdentityOf(req);
    if (!worker) return reply.code(403).send({ success: false, error: 'Current laptop identity required.' });
    const parsed = request.safeParse(req.body);
    if (!parsed.success) return reply.code(400).send({ success: false, error: 'Invalid job request.' });
    const binding = [worker.containerId, worker.sessionId, worker.sessionGeneration].join('/');
    const data = queue.update(worker.employeeId, binding, parsed.data, Date.now());
    if (!data) return reply.code(409).send({ success: false, error: 'Check job status, capacity and current laptop. One job per employee.' });
    reply.header('Cache-Control', 'no-store');
    return { success: true, data };
  });
}
