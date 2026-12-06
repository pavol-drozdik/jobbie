<script setup lang="ts">
import { onMounted, ref, watch } from 'vue'
import Button from 'primevue/button'
import Column from 'primevue/column'
import DataTable from 'primevue/datatable'
import InputText from 'primevue/inputtext'
import Message from 'primevue/message'
import Select from 'primevue/select'
import Tag from 'primevue/tag'
import AdminPageHeader from '../components/layout/AdminPageHeader.vue'
import AdminStatCard from '../components/AdminStatCard.vue'
import { adminApi, adminApiDownload } from '../composables/adminApi'
import { useConfirm } from '../composables/useConfirm'
import { useCursorList } from '../composables/useCursorList'
import type { NewsletterSubscriber, NewsletterSummary, NewsletterSyncStatus } from '../types/newsletter'
import { fmtNum } from '../utils/analytics-format'
import { formatAuditTime } from '../utils/audit-format'
import { formatAdminApiError } from '../utils/format-admin-api-error'

const { confirm } = useConfirm()

const summary = ref<NewsletterSummary | null>(null)
const summaryError = ref<string | null>(null)
const consent = ref<'yes' | 'no' | 'all'>('yes')
const status = ref<NewsletterSyncStatus | 'all'>('all')
const search = ref('')
const exporting = ref(false)
const actionError = ref<string | null>(null)
const actionMessage = ref<string | null>(null)
const withdrawing = ref<string | null>(null)

const consentOptions = [
  { label: 'So súhlasom', value: 'yes' as const },
  { label: 'Súhlas odvolaný', value: 'no' as const },
  { label: 'Všetci', value: 'all' as const },
]
const statusLabels: Record<NewsletterSyncStatus, string> = {
  synced: 'V MailerLite',
  pending: 'Čaká na sync',
  failed: 'Sync zlyhal',
}
const statusSeverity: Record<NewsletterSyncStatus, string> = {
  synced: 'success',
  pending: 'secondary',
  failed: 'danger',
}
const statusOptions = [
  { label: 'Všetky stavy', value: 'all' as const },
  ...(Object.keys(statusLabels) as NewsletterSyncStatus[]).map((s) => ({ label: statusLabels[s], value: s })),
]

function filterQuery(): Record<string, string> {
  const q: Record<string, string> = { consent: consent.value }
  if (status.value !== 'all') q.status = status.value
  if (search.value.trim()) q.q = search.value.trim()
  return q
}

const list = useCursorList<NewsletterSubscriber>('/admin/newsletter/subscribers', filterQuery)

async function loadSummary() {
  const res = await adminApi<NewsletterSummary>('/admin/newsletter/summary')
  if (!res.ok) {
    summaryError.value = formatAdminApiError(res.status, res.body).message
    return
  }
  summaryError.value = null
  summary.value = res.data
}

async function exportCsv() {
  exporting.value = true
  actionError.value = null
  const res = await adminApiDownload('/admin/newsletter/export', {
    query: filterQuery(),
    filename: `jobbie-newsletter-${new Date().toISOString().slice(0, 10)}.csv`,
  })
  exporting.value = false
  if (!res.ok) actionError.value = formatAdminApiError(res.status, res.body).message
}

async function withdraw(row: NewsletterSubscriber) {
  const ok = await confirm({
    title: 'Odvolať súhlas s newsletterom?',
    message: `${row.email} vypadne z exportov. V MailerLite ho odhláste ručne — táto aplikácia MailerLite nemení.`,
    confirmLabel: 'Odvolať súhlas',
    cancelLabel: 'Späť',
    danger: true,
  })
  if (!ok) return
  withdrawing.value = row.email
  actionError.value = null
  actionMessage.value = null
  const res = await adminApi('/admin/newsletter/withdraw-consent', { method: 'POST', body: { email: row.email } })
  withdrawing.value = null
  if (!res.ok) {
    actionError.value = formatAdminApiError(res.status, res.body).message
    return
  }
  actionMessage.value = `Súhlas odvolaný: ${row.email}. Nezabudnite ho odhlásiť aj v MailerLite.`
  void list.reload()
  void loadSummary()
}

let timer: ReturnType<typeof setTimeout> | undefined
watch(search, () => {
  clearTimeout(timer)
  timer = setTimeout(() => void list.reload(), 300)
})
watch([consent, status], () => void list.reload())

onMounted(() => {
  void loadSummary()
  void list.reload()
})
</script>

<template>
  <div class="admin-page">
    <AdminPageHeader
      title="Newsletter"
      subtitle="Odberatelia z formulára v PWA a ich synchronizácia s MailerLite. Export obsahuje len zvolený filter (predvolene so súhlasom)."
    >
      <template #actions>
        <Button label="Export CSV" icon="pi pi-download" size="small" severity="secondary" :loading="exporting" @click="exportCsv" />
      </template>
    </AdminPageHeader>

    <Message v-if="summaryError" severity="error" :closable="false">{{ summaryError }}</Message>
    <div v-if="summary" class="grid gap-4 sm:grid-cols-2 xl:grid-cols-4">
      <AdminStatCard label="Odberatelia so súhlasom" :value="fmtNum(summary.consenting)" :hint="`Noví za 30 dní: ${fmtNum(summary.new_30d)}`" />
      <AdminStatCard label="V MailerLite" :value="fmtNum(summary.synced)" :hint="`Čaká na sync: ${fmtNum(summary.pending)}`" />
      <AdminStatCard
        label="Sync zlyhal"
        :value="fmtNum(summary.failed)"
        :alert="summary.failed > 0"
        hint="Backend to skúša znova automaticky (cron)."
      />
      <AdminStatCard label="Súhlas odvolaný" :value="fmtNum(summary.withdrawn)" />
    </div>

    <Message v-if="actionMessage" severity="success" :closable="false">{{ actionMessage }}</Message>
    <Message v-if="actionError" severity="error" :closable="false">{{ actionError }}</Message>

    <section class="admin-section-card">
      <div class="mb-3 flex flex-wrap items-end gap-4">
        <div class="flex min-w-44 flex-col gap-1">
          <label class="text-xs font-medium text-slate-500">Súhlas</label>
          <Select v-model="consent" :options="consentOptions" option-label="label" option-value="value" />
        </div>
        <div class="flex min-w-44 flex-col gap-1">
          <label class="text-xs font-medium text-slate-500">MailerLite</label>
          <Select v-model="status" :options="statusOptions" option-label="label" option-value="value" />
        </div>
        <div class="flex min-w-56 flex-1 flex-col gap-1">
          <label class="text-xs font-medium text-slate-500">Hľadať</label>
          <InputText v-model="search" placeholder="E-mail alebo meno" />
        </div>
      </div>
      <Message v-if="list.error.value" severity="error" :closable="false">{{ list.error.value }}</Message>
      <DataTable :value="list.items.value" :loading="list.loading.value" data-key="id" size="small" striped-rows class="text-sm">
        <template #empty><span class="text-slate-500">Žiadni odberatelia pre zvolený filter.</span></template>
        <Column header="Prihlásený">
          <template #body="{ data: row }"><span class="mono">{{ formatAuditTime(row.created_at) }}</span></template>
        </Column>
        <Column header="E-mail" field="email" />
        <Column header="Meno">
          <template #body="{ data: row }">{{ row.name || '—' }}</template>
        </Column>
        <Column header="Stav">
          <template #body="{ data: row }">
            <div class="flex flex-wrap gap-1">
              <Tag :value="statusLabels[row.mailerlite_status as NewsletterSyncStatus] ?? row.mailerlite_status" :severity="statusSeverity[row.mailerlite_status as NewsletterSyncStatus] ?? 'secondary'" />
              <Tag v-if="!row.consent" value="Bez súhlasu" severity="warn" />
            </div>
          </template>
        </Column>
        <Column header="">
          <template #body="{ data: row }">
            <Button
              v-if="row.consent"
              label="Odvolať súhlas"
              size="small"
              severity="secondary"
              text
              :loading="withdrawing === row.email"
              :disabled="withdrawing !== null"
              @click="withdraw(row)"
            />
          </template>
        </Column>
      </DataTable>
      <div v-if="list.hasMore.value" class="mt-3 flex justify-center">
        <Button label="Načítať viac" severity="secondary" size="small" :loading="list.loadingMore.value" @click="list.loadMore()" />
      </div>
    </section>
  </div>
</template>
