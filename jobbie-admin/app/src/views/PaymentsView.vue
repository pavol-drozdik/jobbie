<script setup lang="ts">
import { onMounted, ref, watch } from 'vue'
import { RouterLink } from 'vue-router'
import Button from 'primevue/button'
import Column from 'primevue/column'
import DataTable from 'primevue/datatable'
import InputText from 'primevue/inputtext'
import Message from 'primevue/message'
import ProgressSpinner from 'primevue/progressspinner'
import Select from 'primevue/select'
import Tab from 'primevue/tab'
import TabList from 'primevue/tablist'
import TabPanel from 'primevue/tabpanel'
import TabPanels from 'primevue/tabpanels'
import Tabs from 'primevue/tabs'
import Tag from 'primevue/tag'
import AdminPageHeader from '../components/layout/AdminPageHeader.vue'
import AdminStatCard from '../components/AdminStatCard.vue'
import { adminApi } from '../composables/adminApi'
import { useCursorList } from '../composables/useCursorList'
import type {
  FinancialEventRow,
  FulfillmentRow,
  InvoiceEmailRow,
  PaymentsSummary,
  WebhookEventRow,
} from '../types/payments'
import { fmtNum } from '../utils/analytics-format'
import { formatAuditTime } from '../utils/audit-format'
import { formatAdminApiError } from '../utils/format-admin-api-error'
import { formatCents, profileLabel } from '../utils/money-format'

type TabId = 'webhooks' | 'financial' | 'fulfillments' | 'invoices'

const tab = ref<TabId>('webhooks')
const summary = ref<PaymentsSummary | null>(null)
const summaryError = ref<string | null>(null)
const summaryLoading = ref(true)
const stripeBase = ref('https://dashboard.stripe.com')

const webhookStatus = ref<'failed' | 'stuck' | 'processing' | 'processed' | 'all'>('failed')
const webhookType = ref('')
const financialCategory = ref<'all' | 'refund' | 'dispute'>('all')
const invoiceFilter = ref<'stuck' | 'sending' | 'sent' | 'all'>('stuck')

const webhookStatusOptions = [
  { label: 'Zlyhané', value: 'failed' as const },
  { label: 'Zaseknuté (processing)', value: 'stuck' as const },
  { label: 'Spracúvajú sa', value: 'processing' as const },
  { label: 'Spracované', value: 'processed' as const },
  { label: 'Všetky', value: 'all' as const },
]
const financialOptions = [
  { label: 'Všetky', value: 'all' as const },
  { label: 'Refundácie', value: 'refund' as const },
  { label: 'Spory (dispute)', value: 'dispute' as const },
]
const invoiceOptions = [
  { label: 'Zaseknuté odosielanie', value: 'stuck' as const },
  { label: 'Odosielajú sa', value: 'sending' as const },
  { label: 'Odoslané', value: 'sent' as const },
  { label: 'Všetky', value: 'all' as const },
]

const webhooks = useCursorList<WebhookEventRow>('/admin/payments/webhooks', () => {
  const q: Record<string, string> = {}
  const s = webhookStatus.value
  if (s === 'stuck') q.stuck = '1'
  else if (s !== 'all') q.status = s
  if (webhookType.value.trim()) q.type = webhookType.value.trim()
  return q
})
const financial = useCursorList<FinancialEventRow>('/admin/payments/financial-events', (): Record<string, string> =>
  financialCategory.value === 'all' ? {} : { category: financialCategory.value },
)
const fulfillments = useCursorList<FulfillmentRow>('/admin/payments/fulfillments', () => ({}))
const invoices = useCursorList<InvoiceEmailRow>('/admin/payments/invoice-emails', (): Record<string, string> => {
  if (invoiceFilter.value === 'stuck') return { stuck: '1' }
  if (invoiceFilter.value === 'all') return {}
  return { status: invoiceFilter.value }
})

const loaded = new Set<TabId>()
function ensureTab(id: TabId) {
  if (loaded.has(id)) return
  loaded.add(id)
  const list = { webhooks, financial: financial, fulfillments, invoices }[id]
  void list.reload()
}

async function loadSummary() {
  summaryLoading.value = true
  summaryError.value = null
  const res = await adminApi<PaymentsSummary>('/admin/payments/summary')
  summaryLoading.value = false
  if (!res.ok) {
    summaryError.value = formatAdminApiError(res.status, res.body).message
    return
  }
  summary.value = res.data
  stripeBase.value = res.data.stripe_dashboard_base
}

function refreshAll() {
  void loadSummary()
  loaded.clear()
  ensureTab(tab.value)
}

const statusSeverity: Record<string, string> = {
  failed: 'danger',
  processing: 'warn',
  received: 'secondary',
  processed: 'success',
}

function stripeLink(kind: 'events' | 'payments' | 'invoices', id: string | null | undefined): string | null {
  return id ? `${stripeBase.value}/${kind}/${encodeURIComponent(id)}` : null
}

/** Sums over > 1000 rows are lower bounds. */
function partial(flag: boolean): string {
  return flag ? '≥ ' : ''
}

function metaText(m: Record<string, unknown> | null): string {
  if (!m) return ''
  return Object.entries(m)
    .filter(([, v]) => v != null && v !== '')
    .map(([k, v]) => `${k}: ${String(v)}`)
    .join(' · ')
}

let typeTimer: ReturnType<typeof setTimeout> | undefined
watch(webhookType, () => {
  clearTimeout(typeTimer)
  typeTimer = setTimeout(() => void webhooks.reload(), 300)
})
watch(webhookStatus, () => void webhooks.reload())
watch(financialCategory, () => void financial.reload())
watch(invoiceFilter, () => void invoices.reload())
watch(tab, (id) => ensureTab(id))

onMounted(() => {
  void loadSummary()
  ensureTab(tab.value)
})
</script>

<template>
  <div class="admin-page">
    <AdminPageHeader
      title="Platby"
      subtitle="Stav spracovania Stripe: webhooky, pripísané kredity, refundácie a spory, e-maily s faktúrami. Len na čítanie — opravy robte v Stripe alebo cez Podporu."
    >
      <template #actions>
        <Button label="Obnoviť" icon="pi pi-refresh" size="small" severity="secondary" @click="refreshAll" />
      </template>
    </AdminPageHeader>

    <Message v-if="summaryError" severity="error" :closable="false">{{ summaryError }}</Message>
    <div v-if="summaryLoading && !summary" class="flex justify-center py-8"><ProgressSpinner /></div>
    <div v-else-if="summary" class="grid gap-4 sm:grid-cols-2 xl:grid-cols-4">
      <AdminStatCard
        label="Zlyhané webhooky (7 dní)"
        :value="fmtNum(summary.webhooks_7d.failed)"
        :alert="summary.webhooks_7d.failed > 0"
        :hint="`Spolu nevyriešené: ${fmtNum(summary.webhooks_failed_total)} · spracované 7 dní: ${fmtNum(summary.webhooks_7d.processed)}`"
      />
      <AdminStatCard
        label="Zaseknuté webhooky"
        :value="fmtNum(summary.webhooks_stuck)"
        :alert="summary.webhooks_stuck > 0"
        :hint="`V stave processing dlhšie ako ${summary.webhook_stuck_minutes} min — Stripe ich znova nepošle.`"
      />
      <AdminStatCard
        label="Refundácie / spory (30 dní)"
        :value="`${fmtNum(summary.financial_30d.refund.count)} / ${fmtNum(summary.financial_30d.dispute.count)}`"
        :alert="summary.financial_30d.dispute.count > 0"
        :hint="`${partial(summary.financial_30d.sum_partial)}${formatCents(summary.financial_30d.refund.amount_cents)} refundované · ${partial(summary.financial_30d.sum_partial)}${formatCents(summary.financial_30d.dispute.amount_cents)} v sporoch`"
      />
      <AdminStatCard
        label="Faktúry e-mailom"
        :value="fmtNum(summary.invoice_emails.stuck)"
        :alert="summary.invoice_emails.stuck > 0"
        :hint="`zaseknuté (> ${summary.invoice_emails.stale_minutes} min) · odoslané 30 dní: ${fmtNum(summary.invoice_emails.sent_30d)} · kredity 30 dní: ${partial(summary.fulfillments_30d.sum_partial)}${fmtNum(summary.fulfillments_30d.credits)} (${fmtNum(summary.fulfillments_30d.count)} platieb)`"
      />
    </div>

    <Tabs v-model:value="tab">
      <TabList>
        <Tab value="webhooks">Webhooky</Tab>
        <Tab value="financial">Refundácie a spory</Tab>
        <Tab value="fulfillments">Pripísané kredity</Tab>
        <Tab value="invoices">Faktúry e-mailom</Tab>
      </TabList>
      <TabPanels>
        <TabPanel value="webhooks">
          <div class="mb-3 flex flex-wrap items-end gap-4">
            <div class="flex min-w-56 flex-col gap-1">
              <label class="text-xs font-medium text-slate-500">Stav</label>
              <Select v-model="webhookStatus" :options="webhookStatusOptions" option-label="label" option-value="value" />
            </div>
            <div class="flex min-w-56 flex-col gap-1">
              <label class="text-xs font-medium text-slate-500">Typ udalosti (začína na)</label>
              <InputText v-model="webhookType" placeholder="napr. invoice. alebo checkout.session" />
            </div>
          </div>
          <Message v-if="webhooks.error.value" severity="error" :closable="false">{{ webhooks.error.value }}</Message>
          <DataTable :value="webhooks.items.value" :loading="webhooks.loading.value" data-key="stripe_event_id" size="small" striped-rows class="text-sm">
            <template #empty><span class="text-slate-500">Žiadne udalosti pre zvolený filter.</span></template>
            <Column header="Prijaté">
              <template #body="{ data: row }"><span class="mono">{{ formatAuditTime(row.received_at) }}</span></template>
            </Column>
            <Column header="Typ" field="event_type" />
            <Column header="Stav">
              <template #body="{ data: row }">
                <Tag :value="row.processing_status" :severity="statusSeverity[row.processing_status] ?? 'secondary'" />
              </template>
            </Column>
            <Column header="Chyba">
              <template #body="{ data: row }">
                <span class="text-xs text-red-700">{{ row.error_message || '' }}</span>
                <span v-if="row.http_status" class="mono ml-1 text-xs text-slate-500">HTTP {{ row.http_status }}</span>
              </template>
            </Column>
            <Column header="">
              <template #body="{ data: row }">
                <a :href="stripeLink('events', row.stripe_event_id)!" target="_blank" rel="noopener noreferrer" class="mono text-xs text-primary-700 hover:underline">
                  {{ row.stripe_event_id }}
                </a>
              </template>
            </Column>
          </DataTable>
          <div v-if="webhooks.hasMore.value" class="mt-3 flex justify-center">
            <Button label="Načítať viac" severity="secondary" size="small" :loading="webhooks.loadingMore.value" @click="webhooks.loadMore()" />
          </div>
        </TabPanel>

        <TabPanel value="financial">
          <div class="mb-3 flex min-w-56 flex-col gap-1 sm:w-64">
            <label class="text-xs font-medium text-slate-500">Kategória</label>
            <Select v-model="financialCategory" :options="financialOptions" option-label="label" option-value="value" />
          </div>
          <Message v-if="financial.error.value" severity="error" :closable="false">{{ financial.error.value }}</Message>
          <DataTable :value="financial.items.value" :loading="financial.loading.value" data-key="id" size="small" striped-rows class="text-sm">
            <template #empty><span class="text-slate-500">Žiadne refundácie ani spory.</span></template>
            <Column header="Čas">
              <template #body="{ data: row }"><span class="mono">{{ formatAuditTime(row.created_at) }}</span></template>
            </Column>
            <Column header="Kategória">
              <template #body="{ data: row }">
                <Tag :value="row.category === 'dispute' ? 'Spor' : row.category === 'refund' ? 'Refundácia' : row.category" :severity="row.category === 'dispute' ? 'danger' : 'warn'" />
              </template>
            </Column>
            <Column header="Suma">
              <template #body="{ data: row }">{{ formatCents(row.amount_cents, row.currency) }}</template>
            </Column>
            <Column header="Detail">
              <template #body="{ data: row }"><span class="text-xs text-slate-600">{{ metaText(row.metadata) }}</span></template>
            </Column>
            <Column header="">
              <template #body="{ data: row }">
                <a v-if="row.charge_id" :href="stripeLink('payments', row.charge_id)!" target="_blank" rel="noopener noreferrer" class="mono text-xs text-primary-700 hover:underline">
                  {{ row.charge_id }}
                </a>
              </template>
            </Column>
          </DataTable>
          <div v-if="financial.hasMore.value" class="mt-3 flex justify-center">
            <Button label="Načítať viac" severity="secondary" size="small" :loading="financial.loadingMore.value" @click="financial.loadMore()" />
          </div>
        </TabPanel>

        <TabPanel value="fulfillments">
          <p class="m-0 mb-3 text-sm text-slate-500">
            Kredity pripísané po zaplatení balíčka (jeden riadok = jedna platba). Chýbajúce pripísanie u konkrétneho účtu nájdete v Podpore → Billing.
          </p>
          <Message v-if="fulfillments.error.value" severity="error" :closable="false">{{ fulfillments.error.value }}</Message>
          <DataTable :value="fulfillments.items.value" :loading="fulfillments.loading.value" data-key="payment_intent_id" size="small" striped-rows class="text-sm">
            <template #empty><span class="text-slate-500">Zatiaľ žiadne platby za kredity.</span></template>
            <Column header="Čas">
              <template #body="{ data: row }"><span class="mono">{{ formatAuditTime(row.created_at) }}</span></template>
            </Column>
            <Column header="Účet">
              <template #body="{ data: row }">
                <RouterLink :to="`/support/users/${row.user_id}`" class="text-primary-700 hover:underline">{{ profileLabel(row.user, row.user_id) }}</RouterLink>
              </template>
            </Column>
            <Column header="Kredity">
              <template #body="{ data: row }">{{ fmtNum(row.credits) }}</template>
            </Column>
            <Column header="">
              <template #body="{ data: row }">
                <a :href="stripeLink('payments', row.payment_intent_id)!" target="_blank" rel="noopener noreferrer" class="mono text-xs text-primary-700 hover:underline">
                  {{ row.payment_intent_id }}
                </a>
              </template>
            </Column>
          </DataTable>
          <div v-if="fulfillments.hasMore.value" class="mt-3 flex justify-center">
            <Button label="Načítať viac" severity="secondary" size="small" :loading="fulfillments.loadingMore.value" @click="fulfillments.loadMore()" />
          </div>
        </TabPanel>

        <TabPanel value="invoices">
          <div class="mb-3 flex min-w-56 flex-col gap-1 sm:w-64">
            <label class="text-xs font-medium text-slate-500">Stav</label>
            <Select v-model="invoiceFilter" :options="invoiceOptions" option-label="label" option-value="value" />
          </div>
          <p class="m-0 mb-3 text-sm text-slate-500">
            Zaseknuté odosielanie backend sám prevezme pri ďalšom webhooku faktúry. Ak to nepomôže, pošlite faktúru zákazníkovi zo Stripe.
          </p>
          <Message v-if="invoices.error.value" severity="error" :closable="false">{{ invoices.error.value }}</Message>
          <DataTable :value="invoices.items.value" :loading="invoices.loading.value" data-key="stripe_invoice_id" size="small" striped-rows class="text-sm">
            <template #empty><span class="text-slate-500">Žiadne faktúry pre zvolený filter.</span></template>
            <Column header="Začaté">
              <template #body="{ data: row }"><span class="mono">{{ formatAuditTime(row.claimed_at) }}</span></template>
            </Column>
            <Column header="Príjemca" field="recipient_email" />
            <Column header="Stav">
              <template #body="{ data: row }">
                <Tag :value="row.status === 'sent' ? 'Odoslané' : 'Odosiela sa'" :severity="row.status === 'sent' ? 'success' : 'warn'" />
              </template>
            </Column>
            <Column header="">
              <template #body="{ data: row }">
                <a :href="stripeLink('invoices', row.stripe_invoice_id)!" target="_blank" rel="noopener noreferrer" class="mono text-xs text-primary-700 hover:underline">
                  {{ row.stripe_invoice_id }}
                </a>
              </template>
            </Column>
          </DataTable>
          <div v-if="invoices.hasMore.value" class="mt-3 flex justify-center">
            <Button label="Načítať viac" severity="secondary" size="small" :loading="invoices.loadingMore.value" @click="invoices.loadMore()" />
          </div>
        </TabPanel>
      </TabPanels>
    </Tabs>
  </div>
</template>
