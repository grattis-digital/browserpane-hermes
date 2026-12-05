/** A bounded observation validation failure; messages never contain page content. */
export class ObservationError extends Error {
  declare readonly code: string;

  constructor(code: string, message: string) {
    super(message);
    this.name = 'ObservationError';
    this.code = code;
  }
}
