<script setup lang="ts">
import { computed, nextTick, onMounted, ref, watch } from 'vue'
import { RouterLink } from 'vue-router'
import Button from 'primevue/button'
import Column from 'primevue/column'
import DataTable from 'primevue/datatable'
import InputText from 'primevue/inputtext'
import Message from 'primevue/message'
import SelectButton from 'primevue/selectbutton'
import Tag from 'primevue/tag'
import AdminPageHeader from '../components/layout/AdminPageHeader.vue'
import AdminStatCard from '../components/AdminStatCard.vue'
import { adminApi } from '../composables/adminApi'
import { useAdminChart } from '../composables/useAdminChart'
import { useCursorList } from '../composables/useCursorList'
import type { ApiErrorRow, ApiRouteRow, ApiSummary } from '../types/ops'
import { fmtNum } from '../utils/analytics-format'
import { formatAuditTime } from '../utils/audit-format'
import { formatDurationMs } from '../utils/duration-format'
import { formatAdminApiError } from '../utils/format-admin-api-error'

const days = ref<1 | 7 | 30>(7)
const dayOptions = [
  { label: '24 h', value: 1 as const },
  { label: '7 dní', value: 7 as const },
  { label: '30 dní', value: 30 as const },
]
const summary = ref<ApiSummary | null>(null)
const summaryError = ref<string | null>(null)
const loading = ref(false)
const pathFilter = ref('')
const routeSort = ref<'errors' | 'slow'>('errors')
const sortOptions = [
  { label: 'Najviac chýb', value: 'errors' as const },
  { label: 'Najpomalšie', value: 'slow' as const },
]
const canvas = ref<HTMLCanvasElement | null>(null)
const { mountBar, destroyAll } = useAdminChart()

const totals = computed(() => {
  const d = summary.value?.daily ?? []
  const sum = (k: 'sampled_requests' | 'errors_5xx_sampled' | 'errors_4xx_sampled' | 'errors_5xx_logged') =>
    d.reduce((s, r) => s + Number(r[k] ?? 0), 0)
  const sampled = sum('sampled_requests')
  return {
    sampled,
    errors5xx: sum('errors_5xx_logged'),
    rate5xx: sampled > 0 ? sum('errors_5xx_sampled') / sampled : null,
    rate4xx: sampled > 0 ? sum('errors_4xx_sampled') / sampled : null,
  }
})

const sortedRoutes = computed<ApiRouteRow[]>(() => {
  const rows = [...(summary.value?.routes ?? [])]
  if (routeSort.value === 'slow') {
    return rows.filter((r) => r.p95_ms != null).sort((a, b) => (b.p95_ms ?? 0) - (a.p95_ms ?? 0)).slice(0, 30)
  }
  return rows.filter((r) => Number(r.errors_5xx_logged) > 0 || Number(r.errors_4xx_sampled) > 0).slice(0, 30)
})

function pct(rate: number | null): string {
  if (rate == null) return '—'
  return `${(rate * 100).toLocaleString('sk-SK', { maximumFractionDigits: 2 })} %`
}

function routeErrorRate(r: ApiRouteRow): number | null {
  const n = Number(r.sampled_requests)
  return n > 0 ? Number(r.errors_5xx_sampled) / n : null
}

const errors = useCursorList<ApiErrorRow>('/admin/ops/api/errors', () => {
  const q: Record<string, string> = {}
  const p = pathFilter.value.trim()
  if (p.startsWith('/')) q.path = p
  return q
})

function renderChart() {
  destroyAll()
  const rows = summary.value?.daily ?? []
  if (!canvas.value || rows.length === 0) return
  mountBar(
    canvas.value,
    rows.map((r) => new Date(r.day).toLocaleDateString('sk-SK', { day: 'numeric', month: 'numeric' })),
    [{ label: 'Chyby 5xx', data: rows.map((r) => Number(r.errors_5xx_logged)), color: '#dc2626' }],
  )
}

async function loadSummary() {
  loading.value = true
  const res = await adminApi<ApiSummary>('/admin/ops/api/summary', { query: { days: String(days.value) } })
  loading.value = false
  if (!res.ok) {
    summaryError.value = formatAdminApiError(res.status, res.body).message
    summary.value = null
    return
  }
  summaryError.value = null
  summary.value = res.data
  await nextTick()
  renderChart()
}

/** Route pattern `/api/jobs/:id` → prefix before the first placeholder, for the error list filter. */
function filterByRoute(r: ApiRouteRow) {
  pathFilter.value = r.route.split('/:')[0] || r.route
  document.getElementById('api-error-list')?.scrollIntoView({ behavior: 'smooth' })
}

let timer: ReturnType<typeof setTimeout> | undefined
watch(pathFilter, () => {
  clearTimeout(timer)
  timer = setTimeout(() => void errors.reload(), 300)
})
watch(days, () => void loadSummary())
onMounted(() => {
  void loadSummary()
  void errors.reload()
})
</script>

<template>
  <div class="admin-page">
    <AdminPageHeader
      title="API chyby"
      subtitle="Chyby 5xx z hlavného API (ukladajú sa všetky) a latencia ciest. Miera chýb a latencia sa počítajú zo vzorky požiadaviek (AUDIT_API_SAMPLE_RATE, predvolene 2 %), preto sú pri malej prevádzke len orientačné."
    >
      <template #actions>
        <SelectButton v-model="days" :options="dayOptions" option-label="label" option-value="value" :allow-empty="false" size="small" />
      </template>
    </AdminPageHeader>

    <Message v-if="summaryError" severity="error" :closable="false">{{ summaryError }}</Message>
    <div v-if="summary" class="grid gap-4 sm:grid-cols-2 xl:grid-cols-4">
      <AdminStatCard label="Chyby 5xx" :value="fmtNum(totals.errors5xx)" :alert="totals.errors5xx > 0" hint="Všetky uložené 5xx odpovede" />
      <AdminStatCard label="Miera 5xx (vzorka)" :value="pct(totals.rate5xx)" :alert="(totals.rate5xx ?? 0) >= 0.01" />
      <AdminStatCard label="Miera 4xx (vzorka)" :value="pct(totals.rate4xx)" hint="Neplatné vstupy, 401/403/404" />
      <AdminStatCard label="Požiadavky vo vzorke" :value="fmtNum(totals.sampled)" />
    </div>

    <section v-if="summary?.daily.length" class="admin-section-card">
      <h2 class="admin-section-title">Chyby 5xx po dňoch</h2>
      <div class="chart-box chart-box--sm"><canvas ref="canvas" /></div>
    </section>

    <section class="admin-section-card">
      <div class="mb-3 flex flex-wrap items-center justify-between gap-3">
        <h2 class="admin-section-title m-0">Cesty API</h2>
        <SelectButton v-model="routeSort" :options="sortOptions" option-label="label" option-value="value" :allow-empty="false" size="small" />
      </div>
      <DataTable :value="sortedRoutes" :loading="loading" size="small" striped-rows class="text-sm">
        <template #empty>
          <span class="text-slate-500">{{ routeSort === 'errors' ? 'Žiadne chyby v období.' : 'Žiadne požiadavky v období.' }}</span>
        </template>
        <Column header="Cesta">
          <template #body="{ data: row }">
            <button type="button" class="mono cursor-pointer border-0 bg-transparent p-0 text-left text-xs text-primary-700 hover:underline" title="Zobraziť chyby tejto cesty" @click="filterByRoute(row)">
              <span class="font-semibold">{{ row.method }}</span> {{ row.route }}
            </button>
          </template>
        </Column>
        <Column header="5xx">
          <template #body="{ data: row }">
            <span :class="Number(row.errors_5xx_logged) > 0 ? 'font-semibold text-red-700' : ''">{{ fmtNum(Number(row.errors_5xx_logged)) }}</span>
          </template>
        </Column>
        <Column header="Miera 5xx">
          <template #body="{ data: row }">{{ pct(routeErrorRate(row)) }}</template>
        </Column>
        <Column header="4xx (vzorka)">
          <template #body="{ data: row }">{{ fmtNum(Number(row.errors_4xx_sampled)) }}</template>
        </Column>
        <Column header="p50">
          <template #body="{ data: row }">{{ formatDurationMs(row.p50_ms) }}</template>
        </Column>
        <Column header="p95">
          <template #body="{ data: row }">
            <span :class="(row.p95_ms ?? 0) >= 1000 ? 'font-semibold text-amber-700' : ''">{{ formatDurationMs(row.p95_ms) }}</span>
          </template>
        </Column>
        <Column header="Vzorka">
          <template #body="{ data: row }"><span class="text-slate-500">{{ fmtNum(Number(row.sampled_requests)) }}</span></template>
        </Column>
      </DataTable>
    </section>

    <section id="api-error-list" class="admin-section-card">
      <h2 class="admin-section-title">Jednotlivé chyby 5xx</h2>
      <div class="mb-3 flex min-w-64 flex-col gap-1 sm:w-96">
        <label class="text-xs font-medium text-slate-500">Cesta začína</label>
        <InputText v-model="pathFilter" placeholder="/api/jobs" />
      </div>
      <Message v-if="errors.error.value" severity="error" :closable="false">{{ errors.error.value }}</Message>
      <DataTable :value="errors.items.value" :loading="errors.loading.value" data-key="id" size="small" striped-rows class="text-sm">
        <template #empty><span class="text-slate-500">Žiadne chyby 5xx.</span></template>
        <Column header="Čas">
          <template #body="{ data: row }"><span class="mono">{{ formatAuditTime(row.occurred_at) }}</span></template>
        </Column>
        <Column header="Požiadavka">
          <template #body="{ data: row }"><span class="mono text-xs"><span class="font-semibold">{{ row.method }}</span> {{ row.path }}</span></template>
        </Column>
        <Column header="Stav">
          <template #body="{ data: row }"><Tag :value="String(row.status_code)" severity="danger" /></template>
        </Column>
        <Column header="Trvanie">
          <template #body="{ data: row }">{{ formatDurationMs(row.latency_ms) }}</template>
        </Column>
        <Column header="Účet">
          <template #body="{ data: row }">
            <RouterLink v-if="row.user_id" :to="`/support/users/${row.user_id}`" class="text-xs text-primary-700 hover:underline">detail</RouterLink>
            <span v-else class="text-slate-400">anonym</span>
          </template>
        </Column>
        <Column header="Request ID">
          <template #body="{ data: row }"><span class="mono text-xs text-slate-500" title="Hľadajte v logoch backendu">{{ row.request_id ?? '—' }}</span></template>
        </Column>
      </DataTable>
      <div v-if="errors.hasMore.value" class="mt-3 flex justify-center">
        <Button label="Načítať viac" severity="secondary" size="small" :loading="errors.loadingMore.value" @click="errors.loadMore()" />
      </div>
    </section>
  </div>
</template>
