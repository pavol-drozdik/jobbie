import { Injectable, Logger, OnModuleDestroy, OnModuleInit } from '@nestjs/common';
import { InjectQueue } from '@nestjs/bullmq';
import type { Queue } from 'bullmq';
import { Gauge } from 'prom-client';
import { metricsRegistry } from '../observability/metrics';
import { BACKGROUND_QUEUE_NAME } from './background-queue.constants';

export const QUEUE_GAUGE_NAME = 'jobbie_bull_queue_jobs';
export const QUEUE_STATES = ['waiting', 'active', 'delayed', 'failed', 'completed', 'paused'] as const;

/**
 * Exposes BullMQ job counts on `/metrics` as `jobbie_bull_queue_jobs{queue,state}` (admin desktop →
 * Infraštruktúra / Úlohy). Counts are read from Redis at scrape time; on error the gauge keeps its
 * previous values and the scrape still succeeds.
 */
@Injectable()
export class BackgroundQueueMetrics implements OnModuleInit, OnModuleDestroy {
  private readonly logger = new Logger(BackgroundQueueMetrics.name);
  private gauge: Gauge<'queue' | 'state'> | null = null;

  constructor(@InjectQueue(BACKGROUND_QUEUE_NAME) private readonly queue: Queue) {}

  onModuleInit(): void {
    if (metricsRegistry.getSingleMetric(QUEUE_GAUGE_NAME)) return;
    const queue = this.queue;
    const logger = this.logger;
    this.gauge = new Gauge({
      name: QUEUE_GAUGE_NAME,
      help: 'BullMQ jobs by state',
      labelNames: ['queue', 'state'],
      registers: [metricsRegistry],
      async collect() {
        try {
          const counts = await queue.getJobCounts(...QUEUE_STATES);
          for (const state of QUEUE_STATES) {
            this.set({ queue: BACKGROUND_QUEUE_NAME, state }, counts[state] ?? 0);
          }
        } catch (err) {
          logger.debug(`queue counts: ${String(err)}`);
        }
      },
    });
  }

  onModuleDestroy(): void {
    if (this.gauge) metricsRegistry.removeSingleMetric(QUEUE_GAUGE_NAME);
    this.gauge = null;
  }
}
