import { ConfigurationError, RuntimeSettings } from './runtime-settings.ts';

try {
  RuntimeSettings.fromEnvironment(process.env);
  RuntimeSettings.idleSuspendSeconds(process.env);
} catch (error) {
  console.error(error instanceof ConfigurationError && error.code === 'INVALID_CONFIGURATION' ? error.message : 'Configuration validation failed');
  process.exitCode = 1;
}
