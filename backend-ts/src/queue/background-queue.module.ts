import { Module } from '@nestjs/common';
import { BullModule } from '@nestjs/bullmq';
import { isRedisUrlConfigured } from '../search/search-imports';
// eslint-disable-next-line import/no-cycle -- metrics provider reads BACKGROUND_QUEUE_NAME
import { BackgroundQueueMetrics } from './background-queue.metrics';

import { BACKGROUND_QUEUE_NAME } from './background-queue.constants';

export { BACKGROUND_QUEUE_NAME };

const redisQueue = isRedisUrlConfigured();

@Module({
  imports: [
    ...(redisQueue
      ? [BullModule.registerQueue({ name: BACKGROUND_QUEUE_NAME })]
      : []),
  ],
  providers: [...(redisQueue ? [BackgroundQueueMetrics] : [])],
  exports: [...(redisQueue ? [BullModule] : [])],
})
export class BackgroundQueueModule {}
