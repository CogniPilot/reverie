/**
 * @fileoverview Tests for types module utility functions
 *
 * Tests the helper functions for creating response objects,
 * initial state structures, type guards, and error handling utilities.
 */

import { describe, it, expect } from 'vitest';
import {
  createErrorResponse,
  createInitialState,
  ApiErrorCode,
  DEFAULT_CONFIG,
  getErrorMessage,
} from '../src/types.js';

describe('types utility functions', () => {
  describe('createErrorResponse', () => {
    it('should create error response with code only', () => {
      const response = createErrorResponse('NOT_FOUND');

      expect(response.success).toBe(false);
      expect(response.errorCode).toBe('NOT_FOUND');
      expect(response.error).toBe('The requested resource was not found');
    });

    it('should create error response with custom details', () => {
      const response = createErrorResponse('INVALID_INPUT', 'Missing required field: name');

      expect(response.success).toBe(false);
      expect(response.errorCode).toBe('INVALID_INPUT');
      expect(response.error).toBe('Missing required field: name');
    });

    it('should handle all error codes', () => {
      const codes = [
        'NOT_FOUND',
        'INVALID_INPUT',
        'SESSION_BUSY',
        'OPERATION_FAILED',
        'ALREADY_EXISTS',
        'INTERNAL_ERROR',
      ] as const;

      for (const code of codes) {
        const response = createErrorResponse(code);
        expect(response.success).toBe(false);
        expect(response.errorCode).toBe(code);
        expect(response.error).toBeDefined();
      }
    });

    it('should prefer details over default message when provided', () => {
      const response = createErrorResponse('NOT_FOUND', 'Custom not found message');
      expect(response.error).toBe('Custom not found message');
    });

    it('should handle whitespace-only details', () => {
      const response = createErrorResponse('INVALID_INPUT', '   ');
      expect(response.error).toBe('   ');
    });

    it('should handle very long error details', () => {
      const longDetails = 'x'.repeat(10000);
      const response = createErrorResponse('INTERNAL_ERROR', longDetails);
      expect(response.error).toBe(longDetails);
      expect(response.error?.length).toBe(10000);
    });

    it('should handle special characters in details', () => {
      const specialDetails = 'Error: <script>alert("xss")</script> & more "quotes"';
      const response = createErrorResponse('OPERATION_FAILED', specialDetails);
      expect(response.error).toBe(specialDetails);
    });

    it('should handle unicode in details', () => {
      const unicodeDetails = 'Error: 日本語 🚀 émojis';
      const response = createErrorResponse('INVALID_INPUT', unicodeDetails);
      expect(response.error).toBe(unicodeDetails);
    });
  });

  describe('createInitialState', () => {
    it('should create initial app state', () => {
      const state = createInitialState();

      expect(state.sessions).toEqual({});
      expect(state.tasks).toEqual({});
      expect(state.config).toBeDefined();
      expect(state.config.maxConcurrentSessions).toBeGreaterThan(0);
      expect(state.config.pollIntervalMs).toBeGreaterThan(0);
    });

    it('should create state with config from DEFAULT_CONFIG', () => {
      const state = createInitialState();

      // Check that config has required fields
      expect(state.config.maxConcurrentSessions).toBeDefined();
      expect(state.config.pollIntervalMs).toBeDefined();
    });

    it('produces nothing for the retired Ralph loop and auto-respawn', () => {
      const state = createInitialState();

      expect(Object.hasOwn(state, 'ralphLoop')).toBe(false);
      expect(Object.hasOwn(state.config, 'respawn')).toBe(false);
      expect(Object.hasOwn(state.config, 'ralphEnabled')).toBe(false);
    });

    it('should create fresh instances each time', () => {
      const state1 = createInitialState();
      const state2 = createInitialState();

      expect(state1).not.toBe(state2);
      state1.sessions['test'] = {} as any;
      expect(state2.sessions['test']).toBeUndefined();
    });

    it('should have all config fields', () => {
      const state = createInitialState();

      expect(state.config).toHaveProperty('pollIntervalMs');
      expect(state.config).toHaveProperty('defaultTimeoutMs');
      expect(state.config).toHaveProperty('maxConcurrentSessions');
      expect(state.config).toHaveProperty('stateFilePath');
      expect(state.config).toHaveProperty('lastUsedCase');
    });

  });

  describe('DEFAULT_CONFIG', () => {
    it('should have sensible default poll interval', () => {
      expect(DEFAULT_CONFIG.pollIntervalMs).toBeGreaterThanOrEqual(100);
      expect(DEFAULT_CONFIG.pollIntervalMs).toBeLessThanOrEqual(10000);
    });

    it('should have sensible default timeout', () => {
      expect(DEFAULT_CONFIG.defaultTimeoutMs).toBeGreaterThanOrEqual(60000);
    });

    it('should have sensible max concurrent sessions', () => {
      expect(DEFAULT_CONFIG.maxConcurrentSessions).toBeGreaterThan(0);
      expect(DEFAULT_CONFIG.maxConcurrentSessions).toBeLessThanOrEqual(100);
    });

    it('should have null lastUsedCase initially', () => {
      expect(DEFAULT_CONFIG.lastUsedCase).toBeNull();
    });
  });

  // (isError is now an internal helper in src/types/api.ts — no longer a public
  // export; it is covered indirectly via getErrorMessage below.)

  describe('getErrorMessage', () => {
    it('should extract message from Error objects', () => {
      expect(getErrorMessage(new Error('test message'))).toBe('test message');
      expect(getErrorMessage(new TypeError('type error'))).toBe('type error');
    });

    it('should return string errors directly', () => {
      expect(getErrorMessage('string error')).toBe('string error');
    });

    it('should extract message from objects with message property', () => {
      expect(getErrorMessage({ message: 'object message' })).toBe('object message');
    });

    it('should return default message for null/undefined', () => {
      expect(getErrorMessage(null)).toBe('An unknown error occurred');
      expect(getErrorMessage(undefined)).toBe('An unknown error occurred');
    });

    it('should return default message for numbers', () => {
      expect(getErrorMessage(42)).toBe('An unknown error occurred');
      expect(getErrorMessage(NaN)).toBe('An unknown error occurred');
    });

    it('should return default message for booleans', () => {
      expect(getErrorMessage(true)).toBe('An unknown error occurred');
      expect(getErrorMessage(false)).toBe('An unknown error occurred');
    });

    it('should return default message for objects without message', () => {
      expect(getErrorMessage({})).toBe('An unknown error occurred');
      expect(getErrorMessage({ error: 'test' })).toBe('An unknown error occurred');
    });

    it('should handle empty string message', () => {
      expect(getErrorMessage(new Error(''))).toBe('');
      expect(getErrorMessage('')).toBe('');
      expect(getErrorMessage({ message: '' })).toBe('');
    });

    it('should handle non-string message property', () => {
      expect(getErrorMessage({ message: 123 })).toBe('123');
      expect(getErrorMessage({ message: null })).toBe('null');
      expect(getErrorMessage({ message: { nested: true } })).toBe('[object Object]');
    });

    it('should handle arrays', () => {
      expect(getErrorMessage([])).toBe('An unknown error occurred');
      expect(getErrorMessage(['error'])).toBe('An unknown error occurred');
    });

    it('should handle symbols', () => {
      expect(getErrorMessage(Symbol('test'))).toBe('An unknown error occurred');
    });
  });

  describe('Type Definitions', () => {
    describe('SessionStatus', () => {
      it('should support all status values', () => {
        const statuses: Array<'idle' | 'busy' | 'stopped' | 'error'> = ['idle', 'busy', 'stopped', 'error'];
        expect(statuses).toHaveLength(4);
      });
    });
  });

  describe('ApiErrorCode Enum', () => {
    it('should have correct values', () => {
      expect(ApiErrorCode.NOT_FOUND).toBe('NOT_FOUND');
      expect(ApiErrorCode.INVALID_INPUT).toBe('INVALID_INPUT');
      expect(ApiErrorCode.SESSION_BUSY).toBe('SESSION_BUSY');
      expect(ApiErrorCode.OPERATION_FAILED).toBe('OPERATION_FAILED');
      expect(ApiErrorCode.ALREADY_EXISTS).toBe('ALREADY_EXISTS');
      expect(ApiErrorCode.INTERNAL_ERROR).toBe('INTERNAL_ERROR');
    });

    it('should have 14 error codes', () => {
      const codes = Object.values(ApiErrorCode);
      expect(codes).toHaveLength(14);
    });

    it('includes the multi-user error codes', () => {
      expect(ApiErrorCode.FORBIDDEN).toBe('FORBIDDEN');
      expect(ApiErrorCode.PASSWORD_CHANGE_REQUIRED).toBe('PASSWORD_CHANGE_REQUIRED');
      expect(ApiErrorCode.USER_EXISTS).toBe('USER_EXISTS');
      expect(ApiErrorCode.USER_NOT_FOUND).toBe('USER_NOT_FOUND');
      expect(ApiErrorCode.LAST_ADMIN).toBe('LAST_ADMIN');
    });
  });
});
