import { Injectable, Logger, ServiceUnavailableException } from '@nestjs/common';
import type { Invoice, Subscription } from './stripe-types';
import { getInvoiceSubscriptionId } from './stripe-api-compat';
import { AuditService } from '../audit/audit.service';
import { NotificationsService } from '../notifications/notifications.service';
import { SupabaseService } from '../supabase/supabase.service';
import { StripeService } from './stripe.service';
import { CreditsService } from '../billing/credits.service';

function resolveSubscriptionIdFromInvoice(
  invoice: Invoice,
): string | null {
  return getInvoiceSubscriptionId(invoice);
}

function delayMs(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

function extractLatestInvoice(sub: Subscription): Invoice | null {
  const ref = (sub as { latest_invoice?: string | Invoice | null })
    .latest_invoice;
  if (!ref || typeof ref === 'string') {
    return null;
  }
  return ref;
}

function isGrantablePaidSubscriptionInvoice(invoice: Invoice): boolean {
  if (invoice.status !== 'paid') {
    return false;
  }
  const billingReason = invoice.billing_reason;
  return (
    billingReason === 'subscription_create' ||
    billingReason === 'subscription_cycle'
  );
}

const FREE_GRANT_APPLIED_TTL_MS = 6 * 60 * 60 * 1000;
const FREE_GRANT_NOT_APPLICABLE_TTL_MS = 10 * 60 * 1000;
const FREE_GRANT_MEMO_MAX = 50_000;

/** Monthly subscription grants — idempotent via stripe_invoice_id / subscription_period ref. */
@Injectable()
export class SubscriptionCreditsService {
  private readonly logger = new Logger(SubscriptionCreditsService.name);
  /**
   * Per-process memo for ensureFreePlanCreditsForCurrentMonth (called on every GET
   * /profiles/me). key = `${userId}:${yyyy-mm}` → expiry ms. Granted months are cached
   * until month end; "not applicable" outcomes only briefly, so a plan change is seen.
   */
  private readonly freeGrantChecked = new Map<
    string,
    { until: number; applied: boolean }
  >();
  private readonly inFlightFreeGrant = new Map<string, Promise<{ applied: boolean }>>();

  constructor(
    private readonly supabaseService: SupabaseService,
    private readonly audit: AuditService,
    private readonly stripeService: StripeService,
    private readonly notifications: NotificationsService,
    private readonly credits: CreditsService,
  ) {}

  private async ledgerHasPaidInvoiceGrant(
    userId: string,
    invoiceId: string,
  ): Promise<boolean> {
    const { data } = await this.supabaseService
      .getClient()
      .from('credit_ledger')
      .select('id')
      .eq('user_id', userId)
      .eq('stripe_invoice_id', invoiceId)
      .gt('delta', 0)
      .limit(1)
      .maybeSingle();
    return !!data;
  }

  private async ledgerHasFreePeriodGrant(
    userId: string,
    periodYyyymm: string,
  ): Promise<boolean> {
    const { data } = await this.supabaseService
      .getClient()
      .from('credit_ledger')
      .select('id')
      .eq('user_id', userId)
      .eq('ref_type', 'subscription_period')
      .eq('ref_id', periodYyyymm)
      .gt('delta', 0)
      .limit(1)
      .maybeSingle();
    return !!data;
  }

  /**
   * Idempotent: one grant per Stripe invoice (subscription_create / subscription_cycle).
   */
  async grantFromPaidSubscriptionInvoice(
    invoice: Invoice,
  ): Promise<{ applied: boolean }> {
    const subscriptionId = resolveSubscriptionIdFromInvoice(invoice);
    if (!subscriptionId) {
      return { applied: false };
    }
    const billingReason = invoice.billing_reason;
    if (
      billingReason !== 'subscription_create' &&
      billingReason !== 'subscription_cycle'
    ) {
      return { applied: false };
    }
    const supabase = this.supabaseService.getClient();
    let userId: string | null = null;
    let planId: string | null = null;
    const { data: usRow } = await supabase
      .from('user_subscriptions')
      .select('user_id, plan_id')
      .eq('stripe_subscription_id', subscriptionId)
      .maybeSingle();
    if (usRow) {
      const row = usRow as { user_id: string; plan_id: string };
      userId = row.user_id;
      planId = row.plan_id;
    } else {
      const sub = await this.stripeService.retrieveSubscription(subscriptionId);
      if (sub) {
        const meta = (sub.metadata ?? {}) as Record<string, string>;
        userId = meta.user_id?.trim() || null;
        planId = meta.plan_id?.trim() || null;
      }
      if (!userId || !planId) {
        const invMeta = (invoice.metadata ?? {}) as Record<string, string>;
        userId = userId || invMeta.user_id?.trim() || null;
        planId = planId || invMeta.plan_id?.trim() || null;
      }
    }
    if (!userId || !planId) {
      return { applied: false };
    }
    const { data: planRow, error: planErr } = await supabase
      .from('subscription_plans')
      .select('monthly_credits')
      .eq('id', planId)
      .maybeSingle();
    if (planErr || !planRow) {
      return { applied: false };
    }
    const monthly = (planRow as { monthly_credits: number }).monthly_credits;
    if (monthly < 1) {
      return { applied: false };
    }
    const { error: insErr } = await supabase
      .from('subscription_period_credit_grants')
      .insert({
        user_id: userId,
        credits: monthly,
        grant_source: 'stripe_invoice',
        stripe_invoice_id: invoice.id,
        period_yyyymm: null,
      });
    if (insErr) {
      if (insErr.code === '23505') {
        if (await this.ledgerHasPaidInvoiceGrant(userId, invoice.id)) {
          return { applied: true };
        }
        this.logger.warn(
          `subscription_period_credit_grants duplicate without ledger for invoice ${invoice.id}; retrying grant`,
        );
      } else {
        throw new ServiceUnavailableException(insErr.message);
      }
    } else {
      await this.audit.recordAuditEvent({
      actorUserId: userId,
      actorIp: null,
      actorUserAgent: null,
      sessionId: null,
      deviceId: null,
      eventType: 'credits.subscription_invoice',
      subjectType: 'stripe_invoice',
      subjectId: invoice.id,
      payload: {
        subscription_id: subscriptionId,
        credits_added: monthly,
        billing_reason: billingReason,
      },
    });
    }
    try {
      await this.credits.grant(userId, monthly, {
        reason: 'monthly_plan_grant',
        source: 'subscription_grant',
        stripeInvoiceId: invoice.id,
        refType: 'stripe_invoice',
        refId: invoice.id,
      });
    } catch (err) {
      // confirm-subscription and the invoice.paid webhook can race: the loser hits
      // uq_credit_ledger_stripe_invoice_grant. Already granted → success, not 503.
      if (await this.ledgerHasPaidInvoiceGrant(userId, invoice.id)) {
        return { applied: true };
      }
      throw err;
    }
    await this.notifications.createForUser({
      userId,
      type: 'payment_received',
      title: 'Mesačné kredity pripísané',
      body: `Na váš účet bolo pripísaných ${monthly} kreditov z predplatného.`,
      metadata: {},
      omitExternalChannels: true,
    });
    return { applied: true };
  }

  /**
   * Idempotent: grant current UTC month credits for active free (`zadarmo`) subscribers.
   */
  async ensureFreePlanCreditsForCurrentMonth(
    userId: string,
    options?: { bypassCache?: boolean },
  ): Promise<{ applied: boolean }> {
    const periodYyyymm = new Date().toISOString().slice(0, 7);
    const key = `${userId}:${periodYyyymm}`;
    const now = Date.now();
    const cached = options?.bypassCache
      ? undefined
      : this.freeGrantChecked.get(key);
    if (cached && cached.until > now) {
      return { applied: cached.applied };
    }
    // Concurrent tabs share one check instead of racing the grant.
    const pending = options?.bypassCache
      ? undefined
      : this.inFlightFreeGrant.get(key);
    if (pending) return pending;
    const run = this.ensureFreePlanCreditsForCurrentMonthUncached(userId)
      .then((result) => {
        const ttl = result.applied
          ? FREE_GRANT_APPLIED_TTL_MS
          : FREE_GRANT_NOT_APPLICABLE_TTL_MS;
        if (this.freeGrantChecked.size > FREE_GRANT_MEMO_MAX) {
          this.freeGrantChecked.clear();
        }
        this.freeGrantChecked.set(key, {
          until: Date.now() + ttl,
          applied: result.applied,
        });
        return result;
      })
      .finally(() => this.inFlightFreeGrant.delete(key));
    this.inFlightFreeGrant.set(key, run);
    return run;
  }

  private async ensureFreePlanCreditsForCurrentMonthUncached(
    userId: string,
  ): Promise<{ applied: boolean }> {
    const supabase = this.supabaseService.getClient();
    const { data: subRow, error: subErr } = await supabase
      .from('user_subscriptions')
      .select('plan_id')
      .eq('user_id', userId)
      .eq('status', 'active')
      .maybeSingle();
    if (subErr || !subRow) {
      return { applied: false };
    }
    const planId = (subRow as { plan_id: string }).plan_id;
    const { data: planRow, error: planErr } = await supabase
      .from('subscription_plans')
      .select('slug, monthly_credits')
      .eq('id', planId)
      .maybeSingle();
    if (planErr || !planRow) {
      return { applied: false };
    }
    const plan = planRow as { slug: string; monthly_credits: number };
    if (plan.slug !== 'zadarmo' || plan.monthly_credits < 1) {
      return { applied: false };
    }
    const periodYyyymm = new Date().toISOString().slice(0, 7);
    if (await this.ledgerHasFreePeriodGrant(userId, periodYyyymm)) {
      return { applied: true };
    }
    await this.tryGrantFreeMonthlyForUser(
      userId,
      periodYyyymm,
      plan.monthly_credits,
    );
    return {
      applied: await this.ledgerHasFreePeriodGrant(userId, periodYyyymm),
    };
  }

  /**
   * Idempotent: grant monthly credits from the subscription's latest paid invoice.
   */
  async ensureCreditsFromStripeSubscription(
    stripeSubscriptionId: string,
  ): Promise<{ applied: boolean }> {
    const id = stripeSubscriptionId.trim();
    if (!id) {
      return { applied: false };
    }
    const invoice = await this.resolveLatestPaidGrantableInvoice(id);
    if (!invoice) {
      this.logger.warn(
        `ensureCreditsFromStripeSubscription: no grantable paid invoice for ${id}`,
      );
      return { applied: false };
    }
    return this.grantFromPaidSubscriptionInvoice(invoice);
  }

  private async resolveLatestPaidGrantableInvoice(
    stripeSubscriptionId: string,
  ): Promise<Invoice | null> {
    const attempts = 6;
    for (let attempt = 0; attempt < attempts; attempt++) {
      const sub =
        await this.stripeService.retrieveSubscriptionWithLatestInvoice(
          stripeSubscriptionId,
        );
      if (!sub) {
        return null;
      }
      const invoice = extractLatestInvoice(sub);
      if (invoice && isGrantablePaidSubscriptionInvoice(invoice)) {
        return invoice;
      }
      if (attempt < attempts - 1) {
        await delayMs(900);
      }
    }
    return null;
  }

  /**
   * Grants free-plan monthly credits for UTC calendar month `periodYyyymm` (e.g. 2026-05).
   */
  async runFreeMonthlyGrants(periodYyyymm: string): Promise<void> {
    const supabase = this.supabaseService.getClient();
    const { data: planRow, error: planErr } = await supabase
      .from('subscription_plans')
      .select('id, monthly_credits')
      .eq('slug', 'zadarmo')
      .maybeSingle();
    if (planErr || !planRow) {
      this.logger.warn(`runFreeMonthlyGrants: no zadarmo plan (${planErr?.message})`);
      return;
    }
    const plan = planRow as { id: string; monthly_credits: number };
    const credits = plan.monthly_credits;
    if (credits < 1) {
      return;
    }
    const { data: subs, error: subsErr } = await supabase
      .from('user_subscriptions')
      .select('user_id')
      .eq('plan_id', plan.id)
      .eq('status', 'active');
    if (subsErr || !subs?.length) {
      if (subsErr) {
        this.logger.warn(`runFreeMonthlyGrants: ${subsErr.message}`);
      }
      return;
    }
    let failed = 0;
    for (const row of subs as { user_id: string }[]) {
      // One user's failure (RPC/notification error) must not stop grants for everyone after them.
      try {
        await this.tryGrantFreeMonthlyForUser(row.user_id, periodYyyymm, credits);
      } catch (err) {
        failed += 1;
        this.logger.warn(
          `runFreeMonthlyGrants: grant failed for ${row.user_id} ${periodYyyymm}: ${String(err)}`,
        );
      }
    }
    if (failed > 0) {
      this.logger.warn(
        `runFreeMonthlyGrants: ${failed}/${subs.length} grants failed for ${periodYyyymm}`,
      );
    }
  }

  private async tryGrantFreeMonthlyForUser(
    userId: string,
    periodYyyymm: string,
    credits: number,
  ): Promise<void> {
    const supabase = this.supabaseService.getClient();
    const { error: insErr } = await supabase
      .from('subscription_period_credit_grants')
      .insert({
        user_id: userId,
        credits,
        grant_source: 'free_monthly_cron',
        stripe_invoice_id: null,
        period_yyyymm: periodYyyymm,
      });
    if (insErr) {
      if (insErr.code === '23505') {
        if (await this.ledgerHasFreePeriodGrant(userId, periodYyyymm)) {
          return;
        }
        this.logger.warn(
          `subscription_period_credit_grants duplicate without ledger for ${userId} ${periodYyyymm}; retrying grant`,
        );
      } else {
        this.logger.warn(
          `tryGrantFreeMonthlyForUser insert ${userId}: ${insErr.message}`,
        );
        return;
      }
    } else {
      await this.audit.recordAuditEvent({
      actorUserId: userId,
      actorIp: null,
      actorUserAgent: null,
      sessionId: null,
      deviceId: null,
      eventType: 'credits.subscription_monthly_free',
      subjectType: 'subscription_period',
      subjectId: periodYyyymm,
      payload: { credits_added: credits, period: periodYyyymm },
    });
    }
    try {
      await this.credits.grant(userId, credits, {
        reason: 'monthly_plan_grant',
        source: 'free_grant',
        grantPeriod: periodYyyymm,
        refType: 'subscription_period',
        refId: periodYyyymm,
      });
    } catch (err) {
      // Concurrent cron + on-demand grant: the ledger unique index rejects the second
      // grant for the same user/period. Treat "already granted" as success.
      if (await this.ledgerHasFreePeriodGrant(userId, periodYyyymm)) {
        return;
      }
      throw err;
    }
    await this.notifications.createForUser({
      userId,
      type: 'payment_received',
      title: 'Mesačné kredity (Zadarmo)',
      body: `Na váš účet bolo pripísaných ${credits} kreditov za mesiac ${periodYyyymm}.`,
      metadata: {},
      omitExternalChannels: true,
    });
  }
}
