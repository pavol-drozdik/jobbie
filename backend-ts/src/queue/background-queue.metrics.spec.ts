import { metricsRegistry } from '../observability/metrics';
import { BackgroundQueueMetrics, QUEUE_GAUGE_NAME } from './background-queue.metrics';

describe('BackgroundQueueMetrics', () => {
  afterEach(() => metricsRegistry.removeSingleMetric(QUEUE_GAUGE_NAME));

  it('reports job counts per state at scrape time', async () => {
    const queue = { getJobCounts: jest.fn().mockResolvedValue({ waiting: 3, active: 1, failed: 2 }) };
    const m = new BackgroundQueueMetrics(queue as never);
    m.onModuleInit();
    const text = await metricsRegistry.getSingleMetricAsString(QUEUE_GAUGE_NAME);
    expect(text).toContain('jobbie_bull_queue_jobs{queue="background",state="waiting"} 3');
    expect(text).toContain('state="failed"} 2');
    expect(text).toContain('state="delayed"} 0');
    m.onModuleDestroy();
    expect(metricsRegistry.getSingleMetric(QUEUE_GAUGE_NAME)).toBeUndefined();
  });

  it('keeps the scrape working when Redis fails', async () => {
    const queue = { getJobCounts: jest.fn().mockRejectedValue(new Error('down')) };
    const m = new BackgroundQueueMetrics(queue as never);
    m.onModuleInit();
    await expect(metricsRegistry.getSingleMetricAsString(QUEUE_GAUGE_NAME)).resolves.toContain(QUEUE_GAUGE_NAME);
  });
});
