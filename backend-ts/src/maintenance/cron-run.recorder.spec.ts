import 'reflect-metadata';
import { SCHEDULE_CRON_OPTIONS } from '@nestjs/schedule/dist/schedule.constants';
import { Cron } from '@nestjs/schedule';
import { setCronRunClient, TrackCronRun } from './cron-run.recorder';

type Call = { op: string; table: string; payload?: unknown; id?: unknown };

function fakeClient(opts: { failInsert?: boolean } = {}) {
  const calls: Call[] = [];
  const client = {
    from(table: string) {
      return {
        insert(payload: unknown) {
          calls.push({ op: 'insert', table, payload });
          return {
            select: () => ({
              single: async () =>
                opts.failInsert
                  ? { data: null, error: { message: 'relation "cron_runs" does not exist' } }
                  : { data: { id: 'run-1' }, error: null },
            }),
          };
        },
        update(payload: unknown) {
          return {
            eq: async (_col: string, id: unknown) => {
              calls.push({ op: 'update', table, payload, id });
              return { error: null };
            },
          };
        },
      };
    },
  };
  return { client: client as never, calls };
}

class Jobs {
  ran = 0;

  @Cron('5 * * * *')
  @TrackCronRun('ok-job')
  async okJob(): Promise<string> {
    this.ran += 1;
    return 'done';
  }

  @TrackCronRun('bad-job')
  async badJob(): Promise<void> {
    throw new Error('boom');
  }
}

describe('TrackCronRun', () => {
  afterEach(() => setCronRunClient(null));

  it('records start and ok finish, keeps this and the return value', async () => {
    const { client, calls } = fakeClient();
    setCronRunClient(client);
    const jobs = new Jobs();
    await expect(jobs.okJob()).resolves.toBe('done');
    expect(jobs.ran).toBe(1);
    expect(calls[0]).toMatchObject({ op: 'insert', table: 'cron_runs', payload: { job_name: 'ok-job', status: 'running' } });
    expect(calls[1]).toMatchObject({ op: 'update', id: 'run-1', payload: { status: 'ok', error_message: null } });
  });

  it('records the error and rethrows it', async () => {
    const { client, calls } = fakeClient();
    setCronRunClient(client);
    await expect(new Jobs().badJob()).rejects.toThrow('boom');
    expect(calls[1]).toMatchObject({ op: 'update', payload: { status: 'error', error_message: 'Error: boom' } });
  });

  it('still runs the job when recording fails or no client is set', async () => {
    const { client, calls } = fakeClient({ failInsert: true });
    setCronRunClient(client);
    const jobs = new Jobs();
    await expect(jobs.okJob()).resolves.toBe('done');
    expect(calls.filter((c) => c.op === 'update')).toHaveLength(0);
    setCronRunClient(null);
    await expect(jobs.okJob()).resolves.toBe('done');
    expect(jobs.ran).toBe(2);
  });

  it('keeps @Cron metadata on the wrapped method', () => {
    expect(Reflect.getMetadata(SCHEDULE_CRON_OPTIONS, Jobs.prototype.okJob)).toMatchObject({ cronTime: '5 * * * *' });
  });
});
