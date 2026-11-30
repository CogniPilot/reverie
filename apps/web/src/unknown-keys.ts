/**
 * @fileoverview Read a stored file whose strict schema meets keys a newer build wrote.
 *
 * A strict schema refuses an object with keys it does not know. For data this build only reads, or reads and
 * writes back, that refusal turned one key from a newer version (an employee permission, a runtime setting) into an
 * office that could not start. Here the keys the schema reports as unrecognized are taken out and remembered, and
 * the rest is parsed as before: every other problem still fails the read. A writer puts the remembered keys back
 * where they were (`withUnknownKeys`) and refuses only a write that would lose one, or that would put one into another
 * object than the one it came from.
 */
import type { z } from 'zod';

/**
 * One step to the object that held an unknown key: a property name, or an array element by its `id`. An element
 * without an `id` is known by what it held as read (`element`, and `siblings` for each element of its array), so a
 * key is put back only into that same element.
 */
export type UnknownKeyStep =
  | string
  | {
      readonly index: number;
      readonly length: number;
      readonly id?: string;
      readonly element?: string;
      readonly siblings?: readonly string[];
    };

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
    if (result.success)
      return {
        value: result.data,
        unknown: [...identified(unknown, result.data), ...strippedAtTop(pruned, result.data)],
      };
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
  return { value, unknown: [...identified(unknown, value), ...strippedAtTop(pruned, value)] };
}

/** A fixed text of a value: the same for the same content whatever the order of its keys. */
function print(value: unknown): string {
  if (Array.isArray(value)) return `[${value.map(print).join(',')}]`;
  if (!isHolder(value)) return JSON.stringify(value) ?? 'undefined';
  const keys = Object.keys(value).sort();
  return `{${keys.map((key) => `${JSON.stringify(key)}:${print(value[key])}`).join(',')}}`;
}

/** Each step into an element without an `id` learns what that element and its array held, as parsed. */
function identified(unknown: readonly UnknownKey[], parsed: unknown): UnknownKey[] {
  return unknown.map((entry) => {
    let current: unknown = parsed;
    const at = entry.at.map((step) => {
      if (typeof step === 'string') {
        current = isHolder(current) ? current[step] : undefined;
        return step;
      }
      const array = Array.isArray(current) ? (current as unknown[]) : undefined;
      current = array?.[step.index];
      if (step.id !== undefined || !array || array.length !== step.length) return step;
      return { ...step, element: print(current), siblings: array.map(print) };
    });
    return { ...entry, at };
  });
}

/**
 * The element of `array` that a step without an `id` names: the one element that holds what it held as read, or,
 * when it was edited, the element at its place while every other element is as read. Undefined otherwise: a write
 * that removed it, or moved others around it, cannot say which element it is.
 */
function sameElement(array: readonly unknown[], step: Exclude<UnknownKeyStep, string>): unknown {
  const prints = array.map(print);
  const same = prints.flatMap((value, index) => (value === step.element ? [index] : []));
  if (same.length === 1) return array[same[0]!];
  const siblings = step.siblings;
  const inPlace =
    !!siblings &&
    prints.length === siblings.length &&
    prints.every((value, index) => index === step.index || value === siblings[index]);
  return inPlace ? array[step.index] : undefined;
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
    } else if (step.element !== undefined) {
      current = sameElement(current, step);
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
 * no longer has (a removed record); a writer must refuse such a write rather than lose them. `apart`: keys of a list
 * element without an `id` that this write changed beyond telling which element it is (two or more elements changed,
 * or it moved among changed ones). They are put into no element; a writer keeps them in a record of their own and
 * lets the write go through.
 */
export function withUnknownKeys<T>(
  value: T,
  unknown: readonly UnknownKey[]
): { value: T; dropped: string[]; apart: UnknownKey[] } {
  if (unknown.length === 0) return { value, dropped: [], apart: [] };
  const copy = structuredClone(value);
  const dropped: string[] = [];
  const apart: UnknownKey[] = [];
  for (const entry of unknown) {
    const holder = find(copy, entry.at);
    if (holder) {
      if (!(entry.key in holder)) holder[entry.key] = structuredClone(entry.value);
    } else if (knownByContent(entry)) apart.push(entry);
    else dropped.push(describeUnknownKey(entry));
  }
  return { value: copy, dropped, apart };
}

/** The key sat in a list element without an `id`, known only by what it held. */
function knownByContent(entry: UnknownKey): boolean {
  return entry.at.some((step) => typeof step !== 'string' && step.id === undefined && step.element !== undefined);
}
