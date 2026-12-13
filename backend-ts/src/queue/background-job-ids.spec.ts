import { CvPdfQueueService } from '../cv/cv-pdf-queue.service';
import { JobEmailAlertsCronService } from '../job-alerts/job-email-alerts.cron';
import { NotificationJobsService } from '../notifications/notification-jobs.service';
import { SearchAlertsCronService } from '../search/search-alerts.cron';
import { backgroundJobId } from './background-queue.constants';

/** BullMQ throws "Custom Id cannot contain :", which silently stopped every queued job. */
describe('background job ids', () => {
  const add = jest.fn().mockResolvedValue(undefined);
  const queue = { add } as never;
  const lastOptions = () => add.mock.calls[add.mock.calls.length - 1][2];

  beforeEach(() => add.mockClear());

  it('never contain a colon', () => {
    expect(backgroundJobId('cv-pdf', 'abc')).toBe('cv-pdf-abc');
    expect(backgroundJobId('x', 'a:b:c')).toBe('x-a-b-c');
  });

  it('are valid for job alerts', async () => {
    await new JobEmailAlertsCronService({ canRunDispatch: () => true } as never, queue).tick();
    expect(lastOptions().jobId).toMatch(/^job-email-alerts-\d+$/);
  });

  it('are valid for saved-search alerts', async () => {
    await new SearchAlertsCronService({ canRunAlerts: () => true } as never, queue).tick();
    expect(lastOptions().jobId).toMatch(/^search-alerts-\d+$/);
  });

  it('are valid for re-engagement', async () => {
    await new NotificationJobsService({} as never, {} as never, {} as never, queue).reengagement();
    expect(lastOptions().jobId).toMatch(/^reengagement-\d{4}-\d{2}-\d{2}$/);
  });

  it('let a CV be regenerated again after an earlier run finished', () => {
    const service = Object.assign(Object.create(CvPdfQueueService.prototype), { backgroundQueue: queue });
    service.scheduleRegeneration('cv-1', 'user-1');
    expect(lastOptions().jobId).toBe('cv-pdf-cv-1');
    // BullMQ ignores an add() while a finished job with the same id is still kept.
    expect(lastOptions().removeOnComplete).toBe(true);
    expect(lastOptions().removeOnFail).toBe(true);
  });
});
