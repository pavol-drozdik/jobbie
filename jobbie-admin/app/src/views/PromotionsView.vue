<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import { RouterLink } from 'vue-router'
import Button from 'primevue/button'
import Column from 'primevue/column'
import DataTable from 'primevue/datatable'
import Message from 'primevue/message'
import Select from 'primevue/select'
import SelectButton from 'primevue/selectbutton'
import Tag from 'primevue/tag'
import AdminPageHeader from '../components/layout/AdminPageHeader.vue'
import AdminStatCard from '../components/AdminStatCard.vue'
import { adminApi } from '../composables/adminApi'
import { useCursorList } from '../composables/useCursorList'
import type { PromotionRow, PromotionsSummary } from '../types/insights'
import { fmtNum } from '../utils/analytics-format'
import { formatAuditTime } from '../utils/audit-format'
import { formatAdminApiError } from '../utils/format-admin-api-error'
import { profileLabel } from '../utils/money-format'

const summary = ref<PromotionsSummary | null>(null)
const summaryError = ref<string | null>(null)
const type = ref<'job' | 'ad'>('job')
const state = ref<'active' | 'ending' | 'ended' | 'all'>('active')

const typeOptions = [
  { label: 'Inzeráty', value: 'job' as const },
  { label: 'Firemné reklamy', value: 'ad' as const },
]
const stateOptions = [
  { label: 'Aktívne', value: 'active' as const },
  { label: 'Končia do 3 dní', value: 'ending' as const },
  { label: 'Skončené', value: 'ended' as const },
  { label: 'Všetky (podľa nákupu)', value: 'all' as const },
]
const kindLabel: Record<string, string> = {
  urgent_badge: 'Urgentné',
  highlighted_card: 'Zvýraznená karta',
  top_category: 'Top v kategórii',
  homepage_featured: 'Na titulke',
}

const activeJobs = computed(() =>
  Object.values(summary.value?.jobs_active_by_kind ?? {}).reduce((s, n) => s + Number(n), 0),
)
const kindBreakdown = computed(() =>
  Object.entries(summary.value?.jobs_active_by_kind ?? {}).map(([k, n]) => `${kindLabel[k] ?? k}: ${n}`).join(', '),
)

const list = useCursorList<PromotionRow>('/admin/billing/promotions', () => ({ type: type.value, state: state.value }))

async function loadSummary() {
  const res = await adminApi<PromotionsSummary>('/admin/billing/promotions/summary')
  if (!res.ok) {
    summaryError.value = formatAdminApiError(res.status, res.body).message
    return
  }
  summaryError.value = null
  summary.value = res.data
}

function isActive(row: PromotionRow): boolean {
  const now = Date.now()
  return new Date(row.starts_at).getTime() <= now && new Date(row.ends_at).getTime() > now
}

function targetLink(row: PromotionRow): string {
  return row.job_id ? `/support/jobs/${row.job_id}` : `/support/company-ads/${row.company_ad_id}`
}

watch([type, state], () => void list.reload())
onMounted(() => {
  void loadSummary()
  void list.reload()
})
</script>

<template>
  <div class="admin-page">
    <AdminPageHeader
      title="Propagácie"
      subtitle="Platené zvýraznenia inzerátov a firemných reklám (urgentné, zvýraznená karta, top v kategórii, titulka). Za každé sa strhli kredity v čase nákupu."
    />

    <Message v-if="summaryError" severity="error" :closable="false">{{ summaryError }}</Message>
    <div v-if="summary" class="grid gap-4 sm:grid-cols-2 xl:grid-cols-4">
      <AdminStatCard label="Aktívne pri inzerátoch" :value="fmtNum(activeJobs)" :hint="kindBreakdown || 'Žiadne'" />
      <AdminStatCard label="Aktívne pri reklamách" :value="fmtNum(summary.company_ads_active)" />
      <AdminStatCard label="Končia do 3 dní" :value="fmtNum(summary.ending_3d)" hint="Príležitosť pripomenúť predĺženie" />
      <AdminStatCard
        label="Kredity za 30 dní"
        :value="fmtNum(summary.credits_spent_since)"
        :hint="`Nákupov: ${fmtNum(summary.purchases_since)}`"
      />
    </div>

    <section class="admin-section-card">
      <div class="mb-3 flex flex-wrap items-end gap-4">
        <SelectButton v-model="type" :options="typeOptions" option-label="label" option-value="value" :allow-empty="false" size="small" />
        <div class="flex min-w-56 flex-col gap-1">
          <label class="text-xs font-medium text-slate-500">Zobraziť</label>
          <Select v-model="state" :options="stateOptions" option-label="label" option-value="value" />
        </div>
      </div>
      <Message v-if="list.error.value" severity="error" :closable="false">{{ list.error.value }}</Message>
      <DataTable :value="list.items.value" :loading="list.loading.value" data-key="id" size="small" striped-rows class="text-sm">
        <template #empty><span class="text-slate-500">Žiadne propagácie pre zvolený filter.</span></template>
        <Column header="Typ">
          <template #body="{ data: row }">
            <Tag :value="kindLabel[row.kind] ?? row.kind" :severity="isActive(row) ? 'success' : 'secondary'" />
          </template>
        </Column>
        <Column :header="type === 'job' ? 'Inzerát' : 'Reklama'">
          <template #body="{ data: row }">
            <RouterLink :to="targetLink(row)" class="text-primary-700 hover:underline">{{ row.job?.title ?? row.ad?.title ?? 'Bez názvu' }}</RouterLink>
          </template>
        </Column>
        <Column header="Firma">
          <template #body="{ data: row }">
            <RouterLink :to="`/support/users/${row.owner_id}`" class="text-slate-700 hover:underline">{{ profileLabel(row.owner, row.owner_id) }}</RouterLink>
          </template>
        </Column>
        <Column header="Od">
          <template #body="{ data: row }"><span class="mono">{{ formatAuditTime(row.starts_at) }}</span></template>
        </Column>
        <Column header="Do">
          <template #body="{ data: row }"><span class="mono">{{ formatAuditTime(row.ends_at) }}</span></template>
        </Column>
        <Column header="Kredity">
          <template #body="{ data: row }"><span class="mono">{{ row.credits_spent }}</span></template>
        </Column>
      </DataTable>
      <div v-if="list.hasMore.value" class="mt-3 flex justify-center">
        <Button label="Načítať viac" severity="secondary" size="small" :loading="list.loadingMore.value" @click="list.loadMore()" />
      </div>
    </section>
  </div>
</template>
