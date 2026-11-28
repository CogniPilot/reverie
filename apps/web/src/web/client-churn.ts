/**
 * @fileoverview How often each page re-opened its event stream, and how many requests each peer left before their
 * answer was written, over the last ten minutes. A page in a reconnect loop (a browser dropping its own connections, a
 * retry with no backoff) shows here as many stream opens and many abandoned requests.
 *
 * Read-only and for the owner only: `GET /api/system/stats` carries the snapshot as `clientChurn` for the verified
 * owner. In memory, bounded in clients and in events per client; a restart starts it empty.
 *
 * Tests: `test/client-churn.test.ts`.
 *
 * @module web/client-churn
 */
import type { FastifyInstance } from 'fastify';

/** The window every count covers. */
export const CHURN_WINDOW_MS = 10 * 60_000;
/** Clients and peers kept; the one seen longest ago goes first. */
const MAX_KEYS = 256;
/** Events kept per client and kind; older ones go first. */
const MAX_EVENTS = 4096;
/** Routes named per peer in a snapshot. */
const TOP_ROUTES = 5;
/** A page or peer not seen for this long is forgotten: its next stream open is a first one again. */
const KNOWN_MS = 60 * 60_000;

interface Events {
  at: number[];
  /** When this key was first seen, so an open before the window counts the next one as a reconnect. */
  firstAt: number;
  lastAt: number;
  peer?: string;
  routes?: Map<string, number[]>;
}

/** One page's event stream. */
export interface StreamChurnRow {
  clientId: string;
  peer?: string;
  /** Stream opens in the window. */
  opens: number;
  /** Opens in the window that followed an earlier open of the same page. */
  reconnects: number;
  lastAt: number;
}

/** One peer's abandoned requests: the connection closed before the answer was written. */
export interface RequestChurnRow {
  peer: string;
  abandoned: number;
  lastAt: number;
  /** The route patterns left most often, never a concrete path with its ids. */
  routes: Array<{ route: string; count: number }>;
}

export interface ClientChurnSnapshot {
  windowMs: number;
  reconnects: number;
  abandonedRequests: number;
  streams: StreamChurnRow[];
  requests: RequestChurnRow[];
}

export class ClientChurnMeter {
  private readonly streams = new Map<string, Events>();
  private readonly requests = new Map<string, Events>();

  constructor(
    private readonly now: () => number = Date.now,
    readonly windowMs: number = CHURN_WINDOW_MS
  ) {}

  /** A page opened its event stream. `clientId` is the page's own stream id. */
  streamOpened(clientId: string, peer?: string): void {
    const events = this.touch(this.streams, clientId);
    if (peer) events.peer = peer;
  }

  /** A request's connection closed before its answer was written. `route` is the route pattern. */
  requestAbandoned(peer: string, route: string): void {
    const events = this.touch(this.requests, peer);
    const routes = (events.routes ??= new Map());
    const at = routes.get(route) ?? [];
    at.push(this.now());
    if (at.length > MAX_EVENTS) at.shift();
    routes.set(route, at);
    if (routes.size > MAX_KEYS) routes.delete(routes.keys().next().value!);
  }

  snapshot(): ClientChurnSnapshot {
    const since = this.now() - this.windowMs;
    this.prune(since);
    const streams = [...this.streams]
      .filter(([, events]) => events.at.length)
      .map(([clientId, events]) => {
        const opens = events.at.length;
        return {
          clientId,
          ...(events.peer ? { peer: events.peer } : {}),
          opens,
          reconnects: events.firstAt >= since ? opens - 1 : opens,
          lastAt: events.lastAt,
        };
      });
    const requests = [...this.requests]
      .filter(([, events]) => events.at.length)
      .map(([peer, events]) => ({
        peer,
        abandoned: events.at.length,
        lastAt: events.lastAt,
        routes: [...(events.routes ?? [])]
          .map(([route, at]) => ({ route, count: at.length }))
          .sort((a, b) => b.count - a.count)
          .slice(0, TOP_ROUTES),
      }));
    streams.sort((a, b) => b.reconnects - a.reconnects);
    requests.sort((a, b) => b.abandoned - a.abandoned);
    return {
      windowMs: this.windowMs,
      reconnects: streams.reduce((n, row) => n + row.reconnects, 0),
      abandonedRequests: requests.reduce((n, row) => n + row.abandoned, 0),
      streams,
      requests,
    };
  }

  private touch(map: Map<string, Events>, key: string): Events {
    const now = this.now();
    const known = map.get(key);
    const events = known && known.lastAt >= now - KNOWN_MS ? known : { at: [], firstAt: now, lastAt: now };
    events.at.push(now);
    events.lastAt = now;
    if (events.at.length > MAX_EVENTS) events.at.shift();
    map.delete(key); // re-inserted: the map's order is the order last seen
    map.set(key, events);
    if (map.size > MAX_KEYS) map.delete(map.keys().next().value!);
    return events;
  }

  private prune(since: number): void {
    for (const map of [this.streams, this.requests]) {
      for (const [key, events] of map) {
        events.at = events.at.filter((at) => at >= since);
        for (const [route, at] of events.routes ?? []) {
          const kept = at.filter((t) => t >= since);
          if (kept.length) events.routes!.set(route, kept);
          else events.routes!.delete(route);
        }
        if (!events.at.length && events.lastAt < this.now() - KNOWN_MS) map.delete(key);
      }
    }
  }
}

/** The peer a request came from: the tunnel's own client address when it carries one, else the socket's. */
export function churnPeer(req: { headers: Record<string, string | string[] | undefined>; ip: string }): string {
  const tunnel = req.headers['cf-connecting-ip'];
  return (typeof tunnel === 'string' && tunnel) || req.ip;
}

/**
 * Count a request whose connection closed before its answer was written as abandoned. Not the event stream itself, whose
 * reopens are counted where it opens (`streamPath`), and not a socket upgrade.
 */
export function countAbandonedRequests(
  app: FastifyInstance,
  meter: ClientChurnMeter,
  streamPath = '/api/events'
): void {
  app.addHook('onRequest', (req, reply, done) => {
    if (!req.headers.upgrade && req.routeOptions?.url !== streamPath)
      reply.raw.once('close', () => {
        if (!reply.raw.writableFinished) meter.requestAbandoned(churnPeer(req), req.routeOptions?.url ?? 'unmatched');
      });
    done();
  });
}
