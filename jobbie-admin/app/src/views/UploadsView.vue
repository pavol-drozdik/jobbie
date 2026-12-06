<script setup lang="ts">
import { onMounted, ref, watch } from 'vue'
import { RouterLink } from 'vue-router'
import Button from 'primevue/button'
import Column from 'primevue/column'
import DataTable from 'primevue/datatable'
import Message from 'primevue/message'
import Select from 'primevue/select'
import Tag from 'primevue/tag'
import AdminPageHeader from '../components/layout/AdminPageHeader.vue'
import AdminStatCard from '../components/AdminStatCard.vue'
import { adminApi } from '../composables/adminApi'
import { useConfirm } from '../composables/useConfirm'
import { useCursorList } from '../composables/useCursorList'
import type { UploadRow, UploadsSummary } from '../types/ops'
import { fmtNum } from '../utils/analytics-format'
import { formatAuditTime } from '../utils/audit-format'
import { formatAdminApiError } from '../utils/format-admin-api-error'
import { profileLabel } from '../utils/money-format'

type UploadState = 'stuck' | 'failed' | 'processing_failed' | 'processing_stuck' | 'all'

const { confirm } = useConfirm()
const summary = ref<UploadsSummary | null>(null)
const summaryError = ref<string | null>(null)
const state = ref<UploadState>('stuck')
const cleaning = ref(false)
const actionMessage = ref<string | null>(null)
const actionError = ref<string | null>(null)

const stateOptions = [
  { label: 'Zaseknuté (nikdy nedokončené)', value: 'stuck' as const },
  { label: 'Zlyhané', value: 'failed' as const },
  { label: 'Spracovanie zlyhalo', value: 'processing_failed' as const },
  { label: 'Spracovanie visí', value: 'processing_stuck' as const },
  { label: 'Všetky', value: 'all' as const },
]
const statusLabel: Record<string, string> = { pending: 'Čaká', completed: 'Dokončený', failed: 'Zlyhal' }
const statusSeverity: Record<string, string> = { pending: 'warn', completed: 'success', failed: 'danger' }

const list = useCursorList<UploadRow>('/admin/ops/uploads', () => ({ state: state.value }))

function fmtBytes(n: number | null | undefined): string {
  if (n == null) return '—'
  if (n < 1024) return `${n} B`
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(0)} kB`
  return `${(n / 1024 / 1024).toLocaleString('sk-SK', { maximumFractionDigits: 1 })} MB`
}

async function loadSummary() {
  const res = await adminApi<UploadsSummary>('/admin/ops/uploads/summary')
  if (!res.ok) {
    summaryError.value = formatAdminApiError(res.status, res.body).message
    return
  }
  summaryError.value = null
  summary.value = res.data
}

async function cleanup() {
  const ok = await confirm({
    title: 'Vyčistiť zaseknuté uploady?',
    message: `Nedokončené uploady staršie ako ${summary.value?.max_age_minutes ?? 120} min dostanú stav „zlyhal“ a ich súbory sa zmažú zo Storage (rovnako ako hodinová úloha). Používatelia ich už nedokončia.`,
    confirmLabel: 'Vyčistiť',
    cancelLabel: 'Späť',
    danger: true,
  })
  if (!ok) return
  cleaning.value = true
  actionError.value = null
  actionMessage.value = null
  const res = await adminApi<{ cleaned: number; storage_errors: number }>('/admin/ops/uploads/cleanup', { method: 'POST' })
  cleaning.value = false
  if (!res.ok) {
    actionError.value = formatAdminApiError(res.status, res.body).message
    return
  }
  const d = res.data
  actionMessage.value = d?.storage_errors
    ? `Vyčistené: ${d.cleaned}. Súbory sa nepodarilo zmazať pri ${d.storage_errors} — skúste znova neskôr.`
    : `Vyčistené: ${d?.cleaned ?? 0}.`
  void loadSummary()
  void list.reload()
}

watch(state, () => void list.reload())
onMounted(() => {
  void loadSummary()
  void list.reload()
})
</script>

<template>
  <div class="admin-page">
    <AdminPageHeader
      title="Uploady"
      subtitle="Súbory nahrávané cez backend (avatary, logá, CV, prílohy). Zaseknutý upload používateľ začal, no nedokončil — hodinová úloha ich po 2 h čistí sama. Ak ich pribúda, nahrávanie v PWA pravdepodobne padá."
    >
      <template #actions>
        <Button
          label="Vyčistiť zaseknuté"
          icon="pi pi-trash"
          size="small"
          severity="secondary"
          :loading="cleaning"
          :disabled="!summary || summary.stuck === 0"
          @click="cleanup"
        />
      </template>
    </AdminPageHeader>

    <Message v-if="summaryError" severity="error" :closable="false">{{ summaryError }}</Message>
    <div v-if="summary" class="grid gap-4 sm:grid-cols-2 xl:grid-cols-4">
      <AdminStatCard
        label="Zaseknuté uploady"
        :value="fmtNum(summary.stuck)"
        :alert="summary.stuck > 0"
        :hint="`Čakajúce celkom: ${fmtNum(summary.pending)}`"
      />
      <AdminStatCard label="Zlyhané (7 dní)" :value="fmtNum(summary.failed_7d)" :hint="`Dokončené za 7 dní: ${fmtNum(summary.completed_7d)}`" />
      <AdminStatCard label="Spracovanie zlyhalo (7 dní)" :value="fmtNum(summary.processing_failed_7d)" :alert="summary.processing_failed_7d > 0" hint="Kontrola typu / prekódovanie obrázka" />
      <AdminStatCard label="Spracovanie visí" :value="fmtNum(summary.processing_stuck)" :alert="summary.processing_stuck > 0" hint="Dlhšie ako 30 min" />
    </div>

    <Message v-if="actionMessage" severity="success" :closable="false">{{ actionMessage }}</Message>
    <Message v-if="actionError" severity="error" :closable="false">{{ actionError }}</Message>

    <section class="admin-section-card">
      <div class="mb-3 flex min-w-64 flex-col gap-1 sm:w-80">
        <label class="text-xs font-medium text-slate-500">Zobraziť</label>
        <Select v-model="state" :options="stateOptions" option-label="label" option-value="value" />
      </div>
      <Message v-if="list.error.value" severity="error" :closable="false">{{ list.error.value }}</Message>
      <DataTable :value="list.items.value" :loading="list.loading.value" data-key="id" size="small" striped-rows class="text-sm">
        <template #empty><span class="text-slate-500">Nič na zobrazenie.</span></template>
        <Column header="Začaté">
          <template #body="{ data: row }"><span class="mono">{{ formatAuditTime(row.created_at) }}</span></template>
        </Column>
        <Column header="Účet">
          <template #body="{ data: row }">
            <RouterLink :to="`/support/users/${row.user_id}`" class="text-primary-700 hover:underline">{{ profileLabel(row.user, row.user_id) }}</RouterLink>
          </template>
        </Column>
        <Column header="Súbor">
          <template #body="{ data: row }">
            <div class="flex flex-col">
              <span class="max-w-72 truncate" :title="row.original_filename">{{ row.original_filename }}</span>
              <span class="text-xs text-slate-500">{{ row.declared_mime }} · {{ fmtBytes(row.expected_size_bytes) }}</span>
            </div>
          </template>
        </Column>
        <Column header="Účel">
          <template #body="{ data: row }"><span class="mono text-xs">{{ row.purpose }}</span><span class="block text-xs text-slate-500">{{ row.bucket_id }}</span></template>
        </Column>
        <Column header="Stav">
          <template #body="{ data: row }">
            <div class="flex flex-wrap gap-1">
              <Tag :value="statusLabel[row.status] ?? row.status" :severity="statusSeverity[row.status] ?? 'secondary'" />
              <Tag v-if="row.processing_status === 'failed'" value="Spracovanie zlyhalo" severity="danger" />
              <Tag v-else-if="row.status === 'completed' && row.processing_status === 'processing'" value="Spracúva sa" severity="warn" />
            </div>
          </template>
        </Column>
      </DataTable>
      <div v-if="list.hasMore.value" class="mt-3 flex justify-center">
        <Button label="Načítať viac" severity="secondary" size="small" :loading="list.loadingMore.value" @click="list.loadMore()" />
      </div>
    </section>
  </div>
</template>
