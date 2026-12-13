/**
 * The shape of a Docker refusal code: the one rule for keeping a code beside a plan move's error and for publishing
 * it. A leaf with no imports of the office's own modules, so every schema that checks a code can be built while any
 * of them is still loading: the stores build their schemas when their module is evaluated.
 */
export const dockerRefusalCode = /^DOCKER_[A-Z][A-Z0-9]*(?:_[A-Z0-9]+){1,11}$/;
export const DOCKER_REFUSAL_CODE_MAX = 96;

export function isDockerRefusalCode(value: unknown): value is string {
  return typeof value === 'string' && value.length <= DOCKER_REFUSAL_CODE_MAX && dockerRefusalCode.test(value);
}
