import { Injectable, OnModuleDestroy, OnModuleInit } from '@nestjs/common';
import { SupabaseService } from '../supabase/supabase.service';
import { setCronRunClient } from './cron-run.recorder';

/** Gives `@TrackCronRun` its Supabase client (decorators cannot use DI). */
@Injectable()
export class CronRunRecorderBootstrap implements OnModuleInit, OnModuleDestroy {
  constructor(private readonly supabase: SupabaseService) {}

  onModuleInit(): void {
    setCronRunClient(this.supabase.getClient());
  }

  onModuleDestroy(): void {
    setCronRunClient(null);
  }
}
