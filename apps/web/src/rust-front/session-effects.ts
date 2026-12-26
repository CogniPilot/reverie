/** Apply an Office effect only after its native turn is admitted. */
export type SessionEffects<Effect extends string> = Record<Effect, () => void | Promise<void>>;

declare const sessionEffectTurn: unique symbol;
export interface NativeEffectTurn<Effect extends string> {
  readonly [sessionEffectTurn]: true;
  readonly effect: Effect | 'complete';
}

export interface NativeEffectDriver<Effect extends string> {
  run(effect: (turn: NativeEffectTurn<Effect>) => Promise<boolean>): Promise<boolean>;
}

export async function runSessionEffects<Effect extends string>(
  driver: NativeEffectDriver<Effect> | null | undefined,
  authorize: (turn: NativeEffectTurn<Effect>) => boolean,
  effects: SessionEffects<Effect>,
): Promise<boolean> {
  return runNativeTurns(driver, async turn => {
    if (!authorize(turn)) return false;
    if (turn.effect !== 'complete') await effects[turn.effect]();
    return true;
  });
}

export async function runNativeTurns<Turn>(
  driver: { run(effect: (turn: Turn) => Promise<boolean>): Promise<boolean> } | null | undefined,
  apply: (turn: Turn) => Promise<boolean>,
): Promise<boolean> {
  if (!driver) return false;
  let failure: { error: unknown } | undefined;
  const completed = await driver.run(async turn => {
    try {
      return await apply(turn);
    } catch (error) {
      // Preserve typed application errors across the native callback.
      failure = { error };
      return false;
    }
  });
  if (failure) throw failure.error;
  return completed;
}
