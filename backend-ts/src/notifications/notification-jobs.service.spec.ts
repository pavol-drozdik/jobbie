import { NotificationJobsService } from './notification-jobs.service';

const DAY_MS = 24 * 3600 * 1000;

describe('NotificationJobsService.runReengagement', () => {
  it('only selects profiles that became inactive during the last day', async () => {
    const filters: Record<string, string> = {};
    const query: Record<string, unknown> = {};
    for (const m of ['select', 'order', 'limit']) {
      query[m] = () => query;
    }
    query.lte = (_col: string, v: string) => ((filters.lte = v), query);
    query.gt = (_col: string, v: string) => ((filters.gt = v), query);
    query.then = (resolve: (v: unknown) => void) => resolve({ data: [], error: null });
    const supabase = { getClient: () => ({ from: () => query }) };

    await new NotificationJobsService(supabase as never, {} as never, {} as never).runReengagement();

    const newest = new Date(filters.lte).getTime();
    const oldest = new Date(filters.gt).getTime();
    expect(newest - oldest).toBe(DAY_MS);
    expect(Math.abs(Date.now() - 14 * DAY_MS - newest)).toBeLessThan(5000);
  });
});
