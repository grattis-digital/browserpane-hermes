import type { ErrorInfo } from './tool-types.ts';

export class PaneError extends Error {
  declare readonly code: string;

  constructor(code: string, message: string, options?: ErrorOptions) {
    super(message, options);
    this.name = 'PaneError';
    this.code = code;
  }

  static describe(error: unknown): ErrorInfo {
    const message = typeof error === 'object' && error !== null && 'message' in error ? error.message : undefined;
    return { code: error instanceof PaneError ? error.code : 'BROWSER_ERROR',
      message: String(message ?? error).slice(0, 800) };
  }
}
