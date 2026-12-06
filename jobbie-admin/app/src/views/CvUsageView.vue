<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import { RouterLink } from 'vue-router'
import Column from 'primevue/column'
import DataTable from 'primevue/datatable'
import Message from 'primevue/message'
import Select from 'primevue/select'
import Tag from 'primevue/tag'
import AdminPageHeader from '../components/layout/AdminPageHeader.vue'
import AdminStatCard from '../components/AdminStatCard.vue'
import { adminApi } from '../composables/adminApi'
import type { CvUsageResponse, CvUsageRow } from '../types/insights'
import { fmtNum } from '../utils/analytics-format'
import { formatAdminApiError } from '../utils/format-admin-api-error'
import { profileLabel } from '../utils/money-format'

/** Last 12 months, newest first, as `YYYY-MM`. */
const monthOptions = computed(() => {
  const out: { label: string; value: string }[] = []
  const d = new Date()
  d.setUTCDate(1)
  for (let i = 0; i < 12; i++) {
    const value = `${d.getUTCFullYear()}-${String(d.getUTCMonth() + 1).padStart(2, '0')}`
    const label = d.toLocaleDateString('sk-SK', { month: 'long', year: 'numeric', timeZone: 'UTC' })
    out.push({ label, value })
    d.setUTCMonth(d.getUTCMonth() - 1)
  }
  return out
})
const month = ref(monthOptions.value[0].value)
const data = ref<CvUsageResponse | null>(null)
const loading = ref(false)
const error = ref<string | null>(null)
const onlyNear = ref<'all' | 'near'>('all')
const filterOptions = [
  { label: 'Všetky firmy', value: 'all' as const },
  { label: 'Nad 80 % limitu', value: 'near' as const },
]

const rows = computed<CvUsageRow[]>(() =>
  (data.value?.items ?? []).filter((r) => onlyNear.value === 'all' || (r.max_ratio ?? 0) >= 0.8),
)

function usageCell(used: number, limit: number | null | undefined): string {
  return limit == null ? `${used}` : `${used} / ${limit}`
}

function ratioSeverity(r: number | null): string {
  if (r == null) return 'secondary'
  if (r >= 1) return 'danger'
  if (r >= 0.8) return 'warn'
  return 'success'
}

async function load() {
  loading.value = true
  const res = await adminApi<CvUsageResponse>('/admin/billing/cv-usage', { query: { month: month.value } })
  loading.value = false
  if (!res.ok) {
    error.value = formatAdminApiError(res.status, res.body).message
    data.value = null
    return
  }
  error.value = null
  data.value = res.data
}

watch(month, () => void load())
onMounted(load)
</script>

<template>
  <div class="admin-page">
    <AdminPageHeader
      title="CV databáza"
      subtitle="Ako firmy využívajú databázu životopisov v mesiaci: odomknutia, kontakty a otvorené CV (PDF) oproti limitom ich plánu. Firmy pri limite sú kandidáti na vyšší plán; plán sa určuje rovnako ako v backende (bez platného predplatného → Zadarmo)."
    >
      <template #actions>
        <Select v-model="month" :options="monthOptions" option-label="label" option-value="value" class="min-w-48" />
      </template>
    </AdminPageHeader>

    <Message v-if="error" severity="error" :closable="false">{{ error }}</Message>
    <Message v-if="data?.truncated" severity="warn" :closable="false">Zobrazených je prvých 10 000 firiem.</Message>
    <div v-if="data" class="grid gap-4 sm:grid-cols-2 xl:grid-cols-4">
      <AdminStatCard label="Aktívne firmy" :value="fmtNum(data.totals.companies)" hint="Aspoň jedna akcia v mesiaci" />
      <AdminStatCard label="Odomknutia" :value="fmtNum(data.totals.unlocks)" :hint="`Kontakty: ${fmtNum(data.totals.contacts)}`" />
      <AdminStatCard label="Otvorené CV (PDF)" :value="fmtNum(data.totals.pdf_downloads)" />
      <AdminStatCard
        label="Na limite"
        :value="fmtNum(data.totals.at_limit)"
        :hint="`Nad 80 %: ${fmtNum(data.totals.near_limit)}`"
      />
    </div>

    <section class="admin-section-card">
      <div class="mb-3 flex min-w-56 flex-col gap-1 sm:w-64">
        <label class="text-xs font-medium text-slate-500">Zobraziť</label>
        <Select v-model="onlyNear" :options="filterOptions" option-label="label" option-value="value" />
      </div>
      <DataTable :value="rows" :loading="loading" data-key="company_id" size="small" striped-rows class="text-sm" paginator :rows="50">
        <template #empty><span class="text-slate-500">V tomto mesiaci nikto databázu nepoužil.</span></template>
        <Column header="Firma">
          <template #body="{ data: row }">
            <RouterLink :to="`/support/users/${row.company_id}`" class="text-primary-700 hover:underline">{{ profileLabel(row.profile, row.company_id) }}</RouterLink>
          </template>
        </Column>
        <Column header="Plán">
          <template #body="{ data: row }"><span class="text-slate-600">{{ row.plan?.name_sk ?? '—' }}</span></template>
        </Column>
        <Column header="Odomknutia">
          <template #body="{ data: row }"><span class="mono">{{ usageCell(row.unlocks_count, row.plan?.max_cv_unlocks_monthly) }}</span></template>
        </Column>
        <Column header="Kontakty">
          <template #body="{ data: row }"><span class="mono">{{ usageCell(row.contacts_count, row.plan?.max_cv_contacts_monthly) }}</span></template>
        </Column>
        <Column header="CV (PDF)">
          <template #body="{ data: row }"><span class="mono">{{ usageCell(row.pdf_downloads_count, row.plan?.max_cv_pdf_downloads_monthly) }}</span></template>
        </Column>
        <Column header="Využitie">
          <template #body="{ data: row }">
            <Tag v-if="row.max_ratio != null" :value="`${Math.round(row.max_ratio * 100)} %`" :severity="ratioSeverity(row.max_ratio)" />
            <span v-else class="text-xs text-slate-500">bez limitu</span>
          </template>
        </Column>
      </DataTable>
    </section>
  </div>
</template>
