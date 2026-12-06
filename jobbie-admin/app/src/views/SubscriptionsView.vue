<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import { RouterLink } from 'vue-router'
import Button from 'primevue/button'
import Checkbox from 'primevue/checkbox'
import Column from 'primevue/column'
import DataTable from 'primevue/datatable'
import Message from 'primevue/message'
import ProgressSpinner from 'primevue/progressspinner'
import Select from 'primevue/select'
import Tab from 'primevue/tab'
import TabList from 'primevue/tablist'
import TabPanel from 'primevue/tabpanel'
import TabPanels from 'primevue/tabpanels'
import Tabs from 'primevue/tabs'
import Tag from 'primevue/tag'
import ToggleSwitch from 'primevue/toggleswitch'
import AdminPageHeader from '../components/layout/AdminPageHeader.vue'
import { adminApi } from '../composables/adminApi'
import { useConfirm } from '../composables/useConfirm'
import { useCursorList } from '../composables/useCursorList'
import type {
  BillingCatalog,
  CreditPack,
  SubscriptionPlan,
  SubscriptionRow,
  SubscriptionStatus,
} from '../types/subscriptions'
import { fmtNum } from '../utils/analytics-format'
import { formatAuditTime } from '../utils/audit-format'
import { formatAdminApiError } from '../utils/format-admin-api-error'
import { formatCents, profileLabel } from '../utils/money-format'

const { confirm } = useConfirm()

const tab = ref<'subscriptions' | 'catalog'>('subscriptions')

const catalog = ref<BillingCatalog | null>(null)
const catalogLoading = ref(true)
const catalogError = ref<string | null>(null)
const toggleError = ref<string | null>(null)
const toggling = ref<string | null>(null)

const statusFilter = ref<SubscriptionStatus | 'all'>('active')
const planFilter = ref<string>('all')
const onlyPaid = ref(true)
const onlyCanceling = ref(false)

const statusLabels: Record<SubscriptionStatus, string> = {
  active: 'Aktívne',
  canceled: 'Zrušené',
  past_due: 'Po splatnosti',
  unpaid: 'Nezaplatené',
}
const statusSeverity: Record<SubscriptionStatus, string> = {
  active: 'success',
  canceled: 'secondary',
  past_due: 'warn',
  unpaid: 'danger',
}
const statusOptions = [
  ...(Object.keys(statusLabels) as SubscriptionStatus[]).map((s) => ({ label: statusLabels[s], value: s })),
  { label: 'Všetky', value: 'all' as const },
]
const planOptions = computed(() => [
  { label: 'Všetky plány', value: 'all' },
  ...(catalog.value?.plans ?? []).map((p) => ({ label: p.name_sk || p.slug, value: p.id })),
])

const subs = useCursorList<SubscriptionRow>('/admin/subscriptions', () => {
  const q: Record<string, string> = {}
  if (statusFilter.value !== 'all') q.status = statusFilter.value
  if (planFilter.value !== 'all') q.plan_id = planFilter.value
  if (onlyPaid.value) q.paid = '1'
  if (onlyCanceling.value) q.cancel_at_period_end = '1'
  return q
})

/** Active paid MRR from exact per-plan counts. */
const mrrCents = computed(() =>
  (catalog.value?.plans ?? []).reduce(
    (sum, p) => sum + p.price_monthly_cents * (catalog.value?.plan_subscription_counts[p.id]?.active ?? 0),
    0,
  ),
)

async function loadCatalog() {
  catalogLoading.value = true
  catalogError.value = null
  const res = await adminApi<BillingCatalog>('/admin/billing/catalog')
  catalogLoading.value = false
  if (!res.ok) {
    catalogError.value = formatAdminApiError(res.status, res.body).message
    return
  }
  catalog.value = res.data
}

async function setActive(kind: 'plan' | 'pack', item: SubscriptionPlan | CreditPack, active: boolean) {
  const name = ('name_sk' in item && item.name_sk) || item.slug || item.id
  if (!active) {
    const subscribers = kind === 'plan' ? (catalog.value?.plan_subscription_counts[item.id]?.active ?? 0) : 0
    const ok = await confirm({
      title: kind === 'plan' ? 'Skryť plán?' : 'Skryť balíček kreditov?',
      message:
        kind === 'plan'
          ? `Plán „${name}“ zmizne z cenníka a nepôjde kúpiť (do 10 min). ${subscribers} aktívnych predplatiteľov si ho ponechá.`
          : `Balíček „${name}“ zmizne z cenníka a nepôjde kúpiť (do 10 min).`,
      confirmLabel: 'Skryť',
      cancelLabel: 'Späť',
      danger: true,
    })
    if (!ok) return
  }
  toggling.value = item.id
  toggleError.value = null
  const path = kind === 'plan' ? `/admin/billing/plans/${item.id}/active` : `/admin/billing/credit-packs/${item.id}/active`
  const res = await adminApi<{ active: boolean }>(path, { method: 'POST', body: { active } })
  toggling.value = null
  if (!res.ok) {
    toggleError.value = formatAdminApiError(res.status, res.body).message
    return
  }
  item.active = res.data.active
}

function limitText(n: number | null | undefined): string {
  return n == null ? 'bez limitu' : fmtNum(n)
}

watch([statusFilter, planFilter, onlyPaid, onlyCanceling], () => void subs.reload())

onMounted(() => {
  void loadCatalog()
  void subs.reload()
})
</script>

<template>
  <div class="admin-page">
    <AdminPageHeader
      title="Predplatné a cenník"
      subtitle="Kto má aký plán a čo sa dá kúpiť. Ceny a kredity sa menia v DB a v Stripe — tu len skrývate alebo zobrazujete položky cenníka."
    />

    <Message v-if="catalogError" severity="error" :closable="false">{{ catalogError }}</Message>
    <div v-if="catalogLoading && !catalog" class="flex justify-center py-8"><ProgressSpinner /></div>
    <section v-else-if="catalog" class="admin-section-card">
      <div class="flex flex-wrap items-baseline gap-x-8 gap-y-2">
        <div>
          <p class="m-0 text-xs font-semibold uppercase tracking-wide text-slate-500">MRR z aktívnych plánov</p>
          <p class="m-0 mt-1 text-2xl font-bold text-slate-900">{{ formatCents(mrrCents) }}</p>
        </div>
        <div v-for="p in catalog.plans" :key="p.id">
          <p class="m-0 text-xs font-semibold uppercase tracking-wide text-slate-500">{{ p.name_sk || p.slug }}</p>
          <p class="m-0 mt-1 text-sm text-slate-700">
            <strong class="text-lg text-slate-900">{{ fmtNum(catalog.plan_subscription_counts[p.id]?.active ?? 0) }}</strong> aktívnych
            <span v-if="catalog.plan_subscription_counts[p.id]?.canceling" class="text-amber-700">
              · {{ fmtNum(catalog.plan_subscription_counts[p.id]!.canceling) }} končí
            </span>
            <span v-if="catalog.plan_subscription_counts[p.id]?.past_due" class="text-red-700">
              · {{ fmtNum(catalog.plan_subscription_counts[p.id]!.past_due) }} po splatnosti
            </span>
          </p>
        </div>
      </div>
    </section>

    <Tabs v-model:value="tab">
      <TabList>
        <Tab value="subscriptions">Predplatné</Tab>
        <Tab value="catalog">Cenník</Tab>
      </TabList>
      <TabPanels>
        <TabPanel value="subscriptions">
          <div class="mb-3 flex flex-wrap items-end gap-4">
            <div class="flex min-w-44 flex-col gap-1">
              <label class="text-xs font-medium text-slate-500">Stav</label>
              <Select v-model="statusFilter" :options="statusOptions" option-label="label" option-value="value" />
            </div>
            <div class="flex min-w-44 flex-col gap-1">
              <label class="text-xs font-medium text-slate-500">Plán</label>
              <Select v-model="planFilter" :options="planOptions" option-label="label" option-value="value" />
            </div>
            <label class="flex items-center gap-2 text-sm text-slate-700">
              <Checkbox v-model="onlyPaid" binary input-id="subs-paid" />
              Len platené (so Stripe)
            </label>
            <label class="flex items-center gap-2 text-sm text-slate-700">
              <Checkbox v-model="onlyCanceling" binary input-id="subs-canceling" />
              Len končiace k dátumu obnovy
            </label>
          </div>
          <Message v-if="subs.error.value" severity="error" :closable="false">{{ subs.error.value }}</Message>
          <DataTable :value="subs.items.value" :loading="subs.loading.value" data-key="id" size="small" striped-rows class="text-sm">
            <template #empty><span class="text-slate-500">Žiadne predplatné pre zvolený filter.</span></template>
            <Column header="Účet">
              <template #body="{ data: row }">
                <RouterLink :to="`/support/users/${row.user_id}`" class="text-primary-700 hover:underline">{{ profileLabel(row.user, row.user_id) }}</RouterLink>
              </template>
            </Column>
            <Column header="Plán">
              <template #body="{ data: row }">
                {{ row.plan?.name_sk || row.plan?.slug || '—' }}
                <span class="text-xs text-slate-500">{{ row.plan ? formatCents(row.plan.price_monthly_cents) : '' }}</span>
              </template>
            </Column>
            <Column header="Stav">
              <template #body="{ data: row }">
                <div class="flex flex-wrap gap-1">
                  <Tag :value="statusLabels[row.status as SubscriptionStatus] ?? row.status" :severity="statusSeverity[row.status as SubscriptionStatus] ?? 'secondary'" />
                  <Tag v-if="row.cancel_at_period_end" value="Končí" severity="warn" />
                </div>
              </template>
            </Column>
            <Column header="Obnova / koniec">
              <template #body="{ data: row }"><span class="mono">{{ row.current_period_end ? formatAuditTime(row.current_period_end) : '—' }}</span></template>
            </Column>
            <Column header="Od">
              <template #body="{ data: row }"><span class="mono">{{ formatAuditTime(row.created_at) }}</span></template>
            </Column>
            <Column header="">
              <template #body="{ data: row }">
                <a
                  v-if="row.stripe_subscription_id"
                  :href="`${catalog?.stripe_dashboard_base ?? 'https://dashboard.stripe.com'}/subscriptions/${encodeURIComponent(row.stripe_subscription_id)}`"
                  target="_blank"
                  rel="noopener noreferrer"
                  class="mono text-xs text-primary-700 hover:underline"
                >{{ row.stripe_subscription_id }}</a>
              </template>
            </Column>
          </DataTable>
          <div v-if="subs.hasMore.value" class="mt-3 flex justify-center">
            <Button label="Načítať viac" severity="secondary" size="small" :loading="subs.loadingMore.value" @click="subs.loadMore()" />
          </div>
        </TabPanel>

        <TabPanel value="catalog">
          <Message v-if="toggleError" severity="error" :closable="false">{{ toggleError }}</Message>
          <p class="m-0 mb-3 text-sm text-slate-500">
            Skrytá položka zmizne z cenníka v PWA a z pokladne do 10 minút (cache). Existujúci predplatitelia o plán neprídu.
          </p>
          <template v-if="catalog">
            <h2 class="admin-section-title">Plány predplatného</h2>
            <DataTable :value="catalog.plans" data-key="id" size="small" striped-rows class="mb-6 text-sm">
              <Column header="Plán">
                <template #body="{ data: p }">
                  <div class="flex flex-col"><span class="font-medium">{{ p.name_sk }}</span><span class="mono text-xs text-slate-500">{{ p.slug }}</span></div>
                </template>
              </Column>
              <Column header="Cena / mes.">
                <template #body="{ data: p }">{{ formatCents(p.price_monthly_cents) }}</template>
              </Column>
              <Column header="Kredity / mes.">
                <template #body="{ data: p }">{{ fmtNum(p.monthly_credits) }}</template>
              </Column>
              <Column header="Limity">
                <template #body="{ data: p }">
                  <span class="text-xs text-slate-600">
                    ponuky {{ limitText(p.max_active_jobs) }} · CV odomknutia {{ limitText(p.max_cv_unlocks_monthly) }} · kontakty {{ limitText(p.max_cv_contacts_monthly) }} · PDF {{ limitText(p.max_cv_pdf_downloads_monthly) }}
                  </span>
                </template>
              </Column>
              <Column header="Aktívni">
                <template #body="{ data: p }">{{ fmtNum(catalog.plan_subscription_counts[p.id]?.active ?? 0) }}</template>
              </Column>
              <Column header="Stripe cena">
                <template #body="{ data: p }"><span class="mono text-xs">{{ p.stripe_price_id || '—' }}</span></template>
              </Column>
              <Column header="V cenníku">
                <template #body="{ data: p }">
                  <ToggleSwitch :model-value="p.active" :disabled="toggling === p.id" :aria-label="`Zobraziť ${p.name_sk} v cenníku`" @update:model-value="(v: boolean) => setActive('plan', p, v)" />
                </template>
              </Column>
            </DataTable>

            <h2 class="admin-section-title">Balíčky kreditov</h2>
            <DataTable :value="catalog.credit_packs" data-key="id" size="small" striped-rows class="text-sm">
              <Column header="Balíček">
                <template #body="{ data: p }">
                  <div class="flex flex-col">
                    <span class="font-medium">{{ p.name_sk || p.name || p.slug }}</span>
                    <span class="mono text-xs text-slate-500">{{ p.slug }}</span>
                  </div>
                </template>
              </Column>
              <Column header="Kredity">
                <template #body="{ data: p }">{{ fmtNum(p.credits) }}</template>
              </Column>
              <Column header="Cena">
                <template #body="{ data: p }">{{ formatCents(p.unit_amount, p.currency) }}</template>
              </Column>
              <Column header="Štítok">
                <template #body="{ data: p }"><Tag v-if="p.badge" :value="p.badge" severity="info" /></template>
              </Column>
              <Column header="Stripe cena">
                <template #body="{ data: p }"><span class="mono text-xs">{{ p.stripe_price_id || '—' }}</span></template>
              </Column>
              <Column header="V cenníku">
                <template #body="{ data: p }">
                  <ToggleSwitch :model-value="Boolean(p.active)" :disabled="toggling === p.id" :aria-label="`Zobraziť ${p.name_sk || p.slug} v cenníku`" @update:model-value="(v: boolean) => setActive('pack', p, v)" />
                </template>
              </Column>
            </DataTable>
          </template>
        </TabPanel>
      </TabPanels>
    </Tabs>
  </div>
</template>
