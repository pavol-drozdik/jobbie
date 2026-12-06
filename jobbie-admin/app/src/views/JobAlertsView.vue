<script setup lang="ts">
import { computed, nextTick, onMounted, ref } from 'vue'
import { RouterLink } from 'vue-router'
import Button from 'primevue/button'
import Column from 'primevue/column'
import DataTable from 'primevue/datatable'
import Message from 'primevue/message'
import Tag from 'primevue/tag'
import AdminPageHeader from '../components/layout/AdminPageHeader.vue'
import AdminStatCard from '../components/AdminStatCard.vue'
import { adminApi } from '../composables/adminApi'
import { useAdminChart } from '../composables/useAdminChart'
import { useCursorList } from '../composables/useCursorList'
import type { JobAlertsSummary, NeverMatchedAlert } from '../types/insights'
import { fmtNum } from '../utils/analytics-format'
import { formatAuditTime } from '../utils/audit-format'
import { formatAdminApiError } from '../utils/format-admin-api-error'

const summary = ref<JobAlertsSummary | null>(null)
const error = ref<string | null>(null)
const canvas = ref<HTMLCanvasElement | null>(null)
const { mountBar, destroyAll } = useAdminChart()

const freqLabel: Record<string, string> = { immediate: 'Ihneď', daily: 'Denne', weekly: 'Týždenne' }
const freqText = computed(() =>
  Object.entries(summary.value?.stats.by_frequency ?? {})
    .map(([k, n]) => `${freqLabel[k] ?? k}: ${n}`)
    .join(', '),
)

const neverMatched = useCursorList<NeverMatchedAlert>('/admin/job-alerts/never-matched', () => ({}))

function criteria(a: NeverMatchedAlert): string {
  const parts = [a.keywords, a.location, ...(a.categories ?? [])].map((s) => s?.trim()).filter(Boolean)
  return parts.length ? parts.join(' · ') : 'bez kritérií'
}

function renderChart() {
  destroyAll()
  const rows = summary.value?.daily ?? []
  if (!canvas.value || rows.length === 0) return
  mountBar(
    canvas.value,
    rows.map((r) => new Date(r.day).toLocaleDateString('sk-SK', { day: 'numeric', month: 'numeric' })),
    [{ label: 'Odoslané ponuky', data: rows.map((r) => Number(r.jobs_sent)) }],
  )
}

async function load() {
  const res = await adminApi<JobAlertsSummary>('/admin/job-alerts/summary')
  if (!res.ok) {
    error.value = formatAdminApiError(res.status, res.body).message
    return
  }
  error.value = null
  summary.value = res.data
  await nextTick()
  renderChart()
}

onMounted(() => {
  void load()
  void neverMatched.reload()
})
</script>

<template>
  <div class="admin-page">
    <AdminPageHeader
      title="E-mailové alerty"
      subtitle="Upozornenia uchádzačov na nové ponuky. Alerty, ktoré za 14 dní nenašli ani jednu ponuku, ukazujú, čo ľudia hľadajú a na platforme chýba."
    />

    <Message v-if="error" severity="error" :closable="false">{{ error }}</Message>
    <div v-if="summary" class="grid gap-4 sm:grid-cols-2 xl:grid-cols-4">
      <AdminStatCard label="Aktívne alerty" :value="fmtNum(summary.stats.active)" :hint="freqText || `Vypnuté: ${fmtNum(summary.stats.inactive)}`" />
      <AdminStatCard
        label="Odoslané ponuky (30 dní)"
        :value="fmtNum(summary.stats.jobs_sent_since)"
        :hint="`Alertov, ktoré niečo poslali: ${fmtNum(summary.stats.alerts_notified_since)}`"
      />
      <AdminStatCard
        label="Bez jedinej zhody"
        :value="fmtNum(summary.stats.never_matched_14d)"
        :alert="summary.stats.active > 0 && summary.stats.never_matched_14d / summary.stats.active >= 0.5"
        hint="Aktívne aspoň 14 dní"
      />
      <AdminStatCard label="Uložené hľadania s e-mailom" :value="fmtNum(summary.stats.saved_searches_notify)" hint="Samostatný typ upozornení" />
    </div>

    <section v-if="summary?.daily.length" class="admin-section-card">
      <h2 class="admin-section-title">Odoslané ponuky po dňoch</h2>
      <div class="chart-box chart-box--sm"><canvas ref="canvas" /></div>
    </section>

    <section class="admin-section-card">
      <h2 class="admin-section-title">Alerty bez jedinej zhody</h2>
      <Message v-if="neverMatched.error.value" severity="error" :closable="false">{{ neverMatched.error.value }}</Message>
      <DataTable :value="neverMatched.items.value" :loading="neverMatched.loading.value" data-key="id" size="small" striped-rows class="text-sm">
        <template #empty><span class="text-slate-500">Každý alert už niečo našiel.</span></template>
        <Column header="Názov"><template #body="{ data: row }">{{ row.name }}</template></Column>
        <Column header="Hľadá">
          <template #body="{ data: row }"><span class="text-slate-700">{{ criteria(row) }}</span></template>
        </Column>
        <Column header="Frekvencia">
          <template #body="{ data: row }"><Tag :value="freqLabel[row.frequency] ?? row.frequency" severity="secondary" /></template>
        </Column>
        <Column header="Vytvorený">
          <template #body="{ data: row }"><span class="mono">{{ formatAuditTime(row.created_at) }}</span></template>
        </Column>
        <Column header="">
          <template #body="{ data: row }">
            <RouterLink v-if="row.user_id" :to="`/support/users/${row.user_id}`" class="text-xs text-primary-700 hover:underline">účet</RouterLink>
          </template>
        </Column>
      </DataTable>
      <div v-if="neverMatched.hasMore.value" class="mt-3 flex justify-center">
        <Button label="Načítať viac" severity="secondary" size="small" :loading="neverMatched.loadingMore.value" @click="neverMatched.loadMore()" />
      </div>
    </section>
  </div>
</template>
