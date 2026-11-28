/**
 * @fileoverview Read a stored file whose strict schema meets keys a newer build wrote.
 *
 * A strict schema refuses an object with keys it does not know. For data this build only reads, or reads and
 * writes back, that refusal turned one key from a newer version (an employee permission, a runtime setting) into an
 * office that could not start. Here the keys the schema reports as unrecognized are taken out and remembered, and
 * the rest is parsed as before: every other problem still fails the read. A writer puts the remembered keys back
 * where they were (`withUnknownKeys`) and refuses only a write that would lose one.
 */
import type { z } from 'zod';

/** One step to the object that held an unknown key: a property name, or an array element by its `id` or place. */
export type UnknownKeyStep = string | { readonly index: number; readonly length: number; readonly id?: string };

/** A key this build's schema does not know: where it was, its name and its value, kept as read. */
export interface UnknownKey {
  readonly at: readonly UnknownKeyStep[];
  readonly key: string;
  readonly value: unknown;
}

/** Each round removes every unknown key zod reported; nested ones can only appear once their parent parses. */
const MAX_ROUNDS = 16;

type Holder = Record<string, unknown>;

function isHolder(value: unknown): value is Holder {
  return typeof value === 'object' && value !== null;
}

function locate(root: unknown, path: readonly PropertyKey[]): { holder: Holder; at: UnknownKeyStep[] } {
  let current: unknown = root;
  const at: UnknownKeyStep[] = [];
  for (const step of path) {
    if (Array.isArray(current) && typeof step === 'number') {
      const element: unknown = current[step];
      const id = isHolder(element) && typeof element.id === 'string' ? element.id : undefined;
      at.push({ index: step, length: current.length, ...(id === undefined ? {} : { id }) });
      current = element;
    } else if (isHolder(current)) {
      at.push(String(step));
      current = current[String(step)];
    } else {
      throw new Error('An unknown key was reported where there is no object');
    }
  }
  if (!isHolder(current)) throw new Error('An unknown key was reported where there is no object');
  return { holder: current, at };
}

/**
 * Parses `raw` with `schema`, taking out keys the schema does not know. Throws as `schema.parse` does for any other
 * problem. `raw` is not changed.
 */
export function parseKeepingUnknownKeys<S extends z.ZodType>(
  schema: S,
  raw: unknown
): { value: z.infer<S>; unknown: UnknownKey[] } {
  const pruned: unknown = structuredClone(raw);
  const unknown: UnknownKey[] = [];
  for (let round = 0; round < MAX_ROUNDS; round++) {
    const result = schema.safeParse(pruned);
    if (result.success) return { value: result.data, unknown: [...unknown, ...strippedAtTop(pruned, result.data)] };
    const issues = result.error.issues;
    if (issues.some((issue) => issue.code !== 'unrecognized_keys')) throw result.error;
    for (const issue of issues) {
      if (issue.code !== 'unrecognized_keys') continue;
      const { holder, at } = locate(pruned, issue.path);
      for (const key of issue.keys) {
        unknown.push({ at, key, value: holder[key] });
        delete holder[key];
      }
    }
  }
  const value: z.infer<S> = schema.parse(pruned);
  return { value, unknown: [...unknown, ...strippedAtTop(pruned, value)] };
}

/**
 * Top-level keys a non-strict schema dropped without a word: whole sections a newer version added. Deeper objects
 * are compared only where a strict schema reports them, so a field this build drops on purpose stays dropped.
 */
function strippedAtTop(raw: unknown, parsed: unknown): UnknownKey[] {
  if (!isHolder(raw) || Array.isArray(raw) || !isHolder(parsed)) return [];
  return Object.keys(raw)
    .filter((key) => !(key in parsed))
    .map((key) => ({ at: [], key, value: raw[key] }));
}

function find(root: unknown, at: readonly UnknownKeyStep[]): Holder | undefined {
  let current: unknown = root;
  for (const step of at) {
    if (typeof step === 'string') {
      current = isHolder(current) && !Array.isArray(current) ? current[step] : undefined;
    } else if (!Array.isArray(current)) {
      return undefined;
    } else if (step.id !== undefined) {
      const matches = current.filter((element) => isHolder(element) && element.id === step.id);
      current = matches.length === 1 ? matches[0] : undefined;
    } else {
      // Without an id, a place in the array means the same element only while the array keeps its length.
      current = current.length === step.length ? current[step.index] : undefined;
    }
  }
  return isHolder(current) ? current : undefined;
}

/** Where an unknown key was, for a sentence: `employees[id=e1].permissions.manageGoals`. */
export function describeUnknownKey(entry: UnknownKey): string {
  const steps = entry.at.map((step) =>
    typeof step === 'string' ? `.${step}` : step.id !== undefined ? `[id=${step.id}]` : `[${step.index}]`
  );
  return `${steps.join('')}.${entry.key}`.replace(/^\./, '');
}

/**
 * A copy of `value` with every remembered key put back where it was. `dropped` names those whose object this write
 * no longer has (a removed record); a writer must refuse such a write rather than lose them.
 */
export function withUnknownKeys<T>(value: T, unknown: readonly UnknownKey[]): { value: T; dropped: string[] } {
  if (unknown.length === 0) return { value, dropped: [] };
  const copy = structuredClone(value);
  const dropped: string[] = [];
  for (const entry of unknown) {
    const holder = find(copy, entry.at);
    if (!holder) dropped.push(describeUnknownKey(entry));
    else if (!(entry.key in holder)) holder[entry.key] = structuredClone(entry.value);
  }
  return { value: copy, dropped };
}
