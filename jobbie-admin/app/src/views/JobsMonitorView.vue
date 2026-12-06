<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import Button from 'primevue/button'
import Column from 'primevue/column'
import DataTable from 'primevue/datatable'
import Message from 'primevue/message'
import Select from 'primevue/select'
import Tag from 'primevue/tag'
import AdminPageHeader from '../components/layout/AdminPageHeader.vue'
import AdminStatCard from '../components/AdminStatCard.vue'
import { adminApi } from '../composables/adminApi'
import { useCursorList } from '../composables/useCursorList'
import type { CronJobRow, CronJobState, CronRunRow } from '../types/ops'
import { formatAuditTime } from '../utils/audit-format'
import { formatDurationMs } from '../utils/duration-format'
import { formatAdminApiError } from '../utils/format-admin-api-error'

const jobs = ref<CronJobRow[]>([])
const jobsLoading = ref(false)
const jobsError = ref<string | null>(null)
const jobFilter = ref<string>('all')
const statusFilter = ref<'all' | 'ok' | 'error' | 'running'>('all')

const stateLabel: Record<CronJobState, string> = {
  ok: 'OK',
  error: 'Chyba',
  running: 'Beží',
  stuck: 'Zaseknutá',
  overdue: 'Mešká',
  never: 'Zatiaľ nebežala',
}
const stateSeverity: Record<CronJobState, string> = {
  ok: 'success',
  error: 'danger',
  running: 'info',
  stuck: 'danger',
  overdue: 'warn',
  never: 'secondary',
}
const runSeverity: Record<string, string> = { ok: 'success', error: 'danger', running: 'info' }
const runLabel: Record<string, string> = { ok: 'OK', error: 'Chyba', running: 'Beží' }

const problems = computed(() => jobs.value.filter((j) => ['error', 'stuck', 'overdue'].includes(j.state)))
const neverRan = computed(() => jobs.value.filter((j) => j.state === 'never').length)
const errors24h = computed(() => jobs.value.reduce((s, j) => s + (j.errors_24h ?? 0), 0))
const runs24h = computed(() => jobs.value.reduce((s, j) => s + (j.runs_24h ?? 0), 0))

const jobOptions = computed(() => [
  { label: 'Všetky úlohy', value: 'all' },
  ...jobs.value.map((j) => ({ label: j.label, value: j.job_name })),
])
const statusOptions = [
  { label: 'Všetky stavy', value: 'all' as const },
  { label: 'Chyby', value: 'error' as const },
  { label: 'OK', value: 'ok' as const },
  { label: 'Bežiace', value: 'running' as const },
]

const runs = useCursorList<CronRunRow>('/admin/ops/jobs/runs', () => {
  const q: Record<string, string> = {}
  if (jobFilter.value !== 'all') q.job = jobFilter.value
  if (statusFilter.value !== 'all') q.status = statusFilter.value
  return q
})

async function loadJobs() {
  jobsLoading.value = true
  const res = await adminApi<{ items: CronJobRow[] }>('/admin/ops/jobs')
  jobsLoading.value = false
  if (!res.ok) {
    jobsError.value = formatAdminApiError(res.status, res.body).message
    return
  }
  jobsError.value = null
  jobs.value = res.data?.items ?? []
}

function showRuns(job: CronJobRow) {
  jobFilter.value = job.job_name
  statusFilter.value = 'all'
}

function refresh() {
  void loadJobs()
  void runs.reload()
}

watch([jobFilter, statusFilter], () => void runs.reload())
onMounted(refresh)
</script>

<template>
  <div class="admin-page">
    <AdminPageHeader
      title="Plánované úlohy"
      subtitle="Každé spustenie cron úlohy v backende (história 30 dní). Úloha „mešká“, keď nebežala dlhšie ako 1,5× svoj interval — zvyčajne znamená, že backend nebeží alebo cron nie je zapnutý. Fronta úloh (Redis) je na stránke Infra."
    >
      <template #actions>
        <Button label="Obnoviť" icon="pi pi-refresh" size="small" severity="secondary" :loading="jobsLoading" @click="refresh" />
      </template>
    </AdminPageHeader>

    <Message v-if="jobsError" severity="error" :closable="false">{{ jobsError }}</Message>
    <div v-if="jobs.length" class="grid gap-4 sm:grid-cols-2 xl:grid-cols-4">
      <AdminStatCard
        label="Úlohy s problémom"
        :value="String(problems.length)"
        :alert="problems.length > 0"
        :hint="problems.length ? problems.map((p) => p.label).join(', ') : 'Všetko beží podľa plánu'"
      />
      <AdminStatCard label="Chyby za 24 h" :value="String(errors24h)" :alert="errors24h > 0" :hint="`Spustení za 24 h: ${runs24h}`" />
      <AdminStatCard label="Zatiaľ nebežali" :value="String(neverRan)" hint="Týždenné a mesačné úlohy čakajú na svoj termín" />
      <AdminStatCard label="Sledované úlohy" :value="String(jobs.length)" />
    </div>

    <section class="admin-section-card">
      <h2 class="admin-section-title">Úlohy</h2>
      <DataTable :value="jobs" :loading="jobsLoading" data-key="job_name" size="small" striped-rows class="text-sm">
        <template #empty><span class="text-slate-500">Žiadne údaje.</span></template>
        <Column header="Stav">
          <template #body="{ data: row }"><Tag :value="stateLabel[row.state as CronJobState]" :severity="stateSeverity[row.state as CronJobState]" /></template>
        </Column>
        <Column header="Úloha">
          <template #body="{ data: row }">
            <div class="flex flex-col">
              <span class="font-medium text-slate-900">{{ row.label }}</span>
              <span class="mono text-xs text-slate-500">{{ row.job_name }}</span>
            </div>
          </template>
        </Column>
        <Column header="Plán (UTC)">
          <template #body="{ data: row }"><span class="text-slate-600">{{ row.schedule ?? '—' }}</span></template>
        </Column>
        <Column header="Posledné spustenie">
          <template #body="{ data: row }">
            <div v-if="row.last_started_at" class="flex flex-col">
              <span class="mono">{{ formatAuditTime(row.last_started_at) }}</span>
              <span class="text-xs text-slate-500">{{ formatDurationMs(row.last_duration_ms) }}</span>
            </div>
            <span v-else class="text-slate-400">—</span>
          </template>
        </Column>
        <Column header="Posledné OK">
          <template #body="{ data: row }"><span class="mono">{{ row.last_ok_at ? formatAuditTime(row.last_ok_at) : '—' }}</span></template>
        </Column>
        <Column header="24 h">
          <template #body="{ data: row }">
            <span>{{ row.runs_24h ?? 0 }}</span>
            <span v-if="row.errors_24h" class="ml-1 font-semibold text-red-700">({{ row.errors_24h }} chýb)</span>
          </template>
        </Column>
        <Column header="Posledná chyba">
          <template #body="{ data: row }">
            <span v-if="row.last_error" class="line-clamp-2 text-xs text-red-700" :title="row.last_error">{{ row.last_error }}</span>
          </template>
        </Column>
        <Column header="">
          <template #body="{ data: row }">
            <Button v-if="row.last_started_at" label="História" size="small" severity="secondary" text @click="showRuns(row)" />
          </template>
        </Column>
      </DataTable>
      <p class="m-0 mt-3 text-xs text-slate-500">
        Úlohy, ktoré chybu len zalogujú a skončia, sa tu zobrazia ako OK — „Chyba“ znamená, že úloha spadla s výnimkou.
      </p>
    </section>

    <section class="admin-section-card">
      <h2 class="admin-section-title">História spustení</h2>
      <div class="mb-3 flex flex-wrap items-end gap-4">
        <div class="flex min-w-64 flex-col gap-1">
          <label class="text-xs font-medium text-slate-500">Úloha</label>
          <Select v-model="jobFilter" :options="jobOptions" option-label="label" option-value="value" />
        </div>
        <div class="flex min-w-40 flex-col gap-1">
          <label class="text-xs font-medium text-slate-500">Stav</label>
          <Select v-model="statusFilter" :options="statusOptions" option-label="label" option-value="value" />
        </div>
      </div>
      <Message v-if="runs.error.value" severity="error" :closable="false">{{ runs.error.value }}</Message>
      <DataTable :value="runs.items.value" :loading="runs.loading.value" data-key="id" size="small" striped-rows class="text-sm">
        <template #empty><span class="text-slate-500">Žiadne spustenia pre zvolený filter.</span></template>
        <Column header="Začiatok">
          <template #body="{ data: row }"><span class="mono">{{ formatAuditTime(row.started_at) }}</span></template>
        </Column>
        <Column header="Úloha">
          <template #body="{ data: row }"><span class="mono text-xs">{{ row.job_name }}</span></template>
        </Column>
        <Column header="Stav">
          <template #body="{ data: row }"><Tag :value="runLabel[row.status] ?? row.status" :severity="runSeverity[row.status] ?? 'secondary'" /></template>
        </Column>
        <Column header="Trvanie">
          <template #body="{ data: row }">{{ formatDurationMs(row.duration_ms) }}</template>
        </Column>
        <Column header="Inštancia">
          <template #body="{ data: row }"><span class="mono text-xs text-slate-500">{{ row.instance ?? '—' }}</span></template>
        </Column>
        <Column header="Chyba">
          <template #body="{ data: row }"><span v-if="row.error_message" class="text-xs text-red-700">{{ row.error_message }}</span></template>
        </Column>
      </DataTable>
      <div v-if="runs.hasMore.value" class="mt-3 flex justify-center">
        <Button label="Načítať viac" severity="secondary" size="small" :loading="runs.loadingMore.value" @click="runs.loadMore()" />
      </div>
    </section>
  </div>
</template>
