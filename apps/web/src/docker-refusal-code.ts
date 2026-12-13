/** The shape every Docker refusal code has: the one rule for keeping and for publishing a code. */
export const dockerRefusalCode = /^DOCKER_[A-Z][A-Z0-9]*(?:_[A-Z0-9]+){1,11}$/;
export const DOCKER_REFUSAL_CODE_MAX = 96;

export function isDockerRefusalCode(value: unknown): value is string {
  return typeof value === 'string' && value.length <= DOCKER_REFUSAL_CODE_MAX && dockerRefusalCode.test(value);
}
