/** Carry the native creation admission through an already-authorized internal HTTP request. */
import { AsyncLocalStorage } from 'node:async_hooks';
import { isDeepStrictEqual } from 'node:util';
import type { FastifyRequest } from 'fastify';
import { ownerFor } from '../web/route-helpers.js';
import { nativeOffice } from './native-module.js';

interface CreationInput {
  owner: string | undefined;
  payload: unknown;
  authorized(): boolean;
}

interface CreationEvidence {
  method: string;
  url: string;
  route: string;
  owner: string | undefined;
  payloadMatches: boolean;
  sameRequest: boolean;
}

export interface NativeCreationAdmission {
  readonly deferred: boolean;
  claim(evidence: CreationEvidence): boolean;
  current(evidence: CreationEvidence): boolean;
  close(): void;
}

interface CreationFence {
  payload: unknown;
  authorized(): boolean;
  admission: NativeCreationAdmission;
  request?: FastifyRequest;
}

const fences = new AsyncLocalStorage<CreationFence>();

async function withCreation<T>(input: CreationInput, deferred: boolean, create: () => Promise<T>): Promise<T> {
  const fence: CreationFence = {
    payload: structuredClone(input.payload),
    authorized: input.authorized,
    admission: new (nativeOffice().OfficeCreationAdmission)(deferred, input.owner),
  };
  return fences.run(fence, async () => {
    try {
      if (!fence.authorized()) throw new Error('Session creation admission was revoked before dispatch');
      return await create();
    } finally {
      fence.admission.close();
    }
  });
}

/** The nested request still passes the ordinary owner or delegated authentication. */
export function withSessionCreateAdmission<T>(input: CreationInput, create: () => Promise<T>): Promise<T> {
  return withCreation(input, false, create);
}

/** A boxed hire records the session here and starts its agent inside its own laptop. */
export function withDeferredQuickStart<T>(input: CreationInput, create: () => Promise<T>): Promise<T> {
  return withCreation(input, true, create);
}

export function sessionCreateAdmission(req: FastifyRequest): { deferred: boolean; current(): boolean } | undefined {
  const fence = fences.getStore();
  if (!fence) return undefined;
  const evidence = (): CreationEvidence => ({
    method: req.method,
    url: req.url,
    route: req.routeOptions.url ?? '',
    owner: ownerFor(req),
    payloadMatches: isDeepStrictEqual(req.body, fence.payload),
    sameRequest: fence.request === req,
  });
  if (!fence.request && fence.admission.claim(evidence())) fence.request = req;
  return { deferred: fence.admission.deferred, current: () => fence.admission.current(evidence()) && fence.authorized() };
}
