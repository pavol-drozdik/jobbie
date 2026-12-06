import { Logger } from '@nestjs/common';
import type { SupabaseClient } from '@supabase/supabase-js';
import { hostname } from 'node:os';

/**
 * Records scheduled-job executions in `cron_runs` (admin desktop → Úlohy).
 *
 * Usage — put it *below* `@Cron(...)` so it wraps the method body:
 *
 *   @Cron('5 * * * *')
 *   @TrackCronRun('job-listing-expiry')
 *   async run() { ... }
 *
 * Recording never affects the job: if the table is missing (migration not applied) or the
 * insert fails, the job still runs and only a debug line is logged.
 */

const logger = new Logger('CronRunRecorder');
let client: SupabaseClient | null = null;
const instance = (process.env.HOSTNAME || hostname() || '').slice(0, 200) || null;

/** Wired once at startup by `CronRunRecorderBootstrap`. */
export function setCronRunClient(c: SupabaseClient | null): void {
  client = c;
}

const MAX_ERROR_CHARS = 2000;

function errorText(err: unknown): string {
  const raw = err instanceof Error ? `${err.name}: ${err.message}` : String(err);
  return raw.slice(0, MAX_ERROR_CHARS);
}

async function recordStart(jobName: string): Promise<string | null> {
  if (!client) return null;
  try {
    const { data, error } = await client
      .from('cron_runs')
      .insert({ job_name: jobName, instance, status: 'running' })
      .select('id')
      .single();
    if (error) {
      logger.debug(`cron_runs start ${jobName}: ${error.message}`);
      return null;
    }
    return (data as { id: string } | null)?.id ?? null;
  } catch (err) {
    logger.debug(`cron_runs start ${jobName}: ${String(err)}`);
    return null;
  }
}

async function recordFinish(
  id: string | null,
  status: 'ok' | 'error',
  startedMs: number,
  errorMessage: string | null,
): Promise<void> {
  if (!client || !id) return;
  try {
    const { error } = await client
      .from('cron_runs')
      .update({
        status,
        finished_at: new Date().toISOString(),
        duration_ms: Math.max(0, Date.now() - startedMs),
        error_message: errorMessage,
      })
      .eq('id', id);
    if (error) logger.debug(`cron_runs finish: ${error.message}`);
  } catch (err) {
    logger.debug(`cron_runs finish: ${String(err)}`);
  }
}

export function TrackCronRun(jobName: string): MethodDecorator {
  return (_target, _key, descriptor: PropertyDescriptor) => {
    const original = descriptor.value as (...args: unknown[]) => unknown;
    const wrapped = async function (this: unknown, ...args: unknown[]) {
      const started = Date.now();
      const runId = await recordStart(jobName);
      try {
        const result = await original.apply(this, args);
        await recordFinish(runId, 'ok', started, null);
        return result;
      } catch (err) {
        await recordFinish(runId, 'error', started, errorText(err));
        throw err;
      }
    };
    // Keep metadata set by decorators applied before this one (e.g. @Cron listed below it).
    for (const key of Reflect.getMetadataKeys(original)) {
      Reflect.defineMetadata(key, Reflect.getMetadata(key, original), wrapped);
    }
    Object.defineProperty(wrapped, 'name', { value: original.name });
    descriptor.value = wrapped;
    return descriptor;
  };
}
