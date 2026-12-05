<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import Button from 'primevue/button'
import Column from 'primevue/column'
import DataTable from 'primevue/datatable'
import InputText from 'primevue/inputtext'
import Message from 'primevue/message'
import ProgressSpinner from 'primevue/progressspinner'
import Select from 'primevue/select'
import Tag from 'primevue/tag'
import { adminApi, adminApiDownload } from '../composables/adminApi'
import { useConfirm } from '../composables/useConfirm'
import AdminPageHeader from '../components/layout/AdminPageHeader.vue'
import type {
  JobListingFacebookFilter,
  JobListingItem,
  JobListingListResponse,
} from '../types/job-listings'
import {
  auditPresetToRange,
  formatAuditTime,
  formatDateRangeLabel,
} from '../utils/audit-format'
import { formatAdminApiError } from '../utils/format-admin-api-error'

const { confirm } = useConfirm()

const preset = ref<'7d' | '30d' | '90d' | 'all'>('30d')
const facebookFilter = ref<JobListingFacebookFilter>('not_posted')
const cityQuery = ref('')
const searchQuery = ref('')
const limit = 100

const loading = ref(true)
const loadingMore = ref(false)
const exporting = ref(false)
const marking = ref(false)
const error = ref<string | null>(null)
const exportError = ref<string | null>(null)
const actionError = ref<string | null>(null)
const actionSuccess = ref<string | null>(null)
const items = ref<JobListingItem[]>([])
const selected = ref<JobListingItem[]>([])
const nextCursor = ref<string | null>(null)
const dateLabel = ref('')
const copiedId = ref<string | null>(null)

const presetOptions = [
  { label: '7 dní', value: '7d' as const },
  { label: '30 dní', value: '30d' as const },
  { label: '90 dní', value: '90d' as const },
  { label: 'Všetko', value: 'all' as const },
]

const facebookOptions: { label: string; value: JobListingFacebookFilter }[] = [
  { label: 'Ešte nezverejnené na FB', value: 'not_posted' },
  { label: 'Už zverejnené na FB', value: 'posted' },
  { label: 'Všetky', value: 'all' },
]

const hasMore = computed(() => Boolean(nextCursor.value))
const selectedIds = computed(() => selected.value.map((row) => row.id))

function filterQuery(): Record<string, string> {
  const q: Record<string, string> = { facebook: facebookFilter.value }
  const city = cityQuery.value.trim()
  if (city) q.city = city
  const term = searchQuery.value.trim()
  if (term) q.q = term
  if (preset.value !== 'all') {
    const range = auditPresetToRange(preset.value)
    q.from = range.from
    q.to = range.to
    dateLabel.value = formatDateRangeLabel(range.from, range.to)
  } else {
    dateLabel.value = 'Všetky zverejnené ponuky'
  }
  return q
}

function formatSalary(row: JobListingItem): string {
  if (row.salary?.trim()) return row.salary
  const fmt = (n: number) => n.toLocaleString('sk-SK')
  if (row.salary_min != null && row.salary_max != null && row.salary_min !== row.salary_max) {
    return `${fmt(row.salary_min)} – ${fmt(row.salary_max)} €`
  }
  const single = row.salary_min ?? row.salary_max
  if (single != null) return `${fmt(single)} €`
  return row.salary_negotiable ? 'Dohodou' : '—'
}

async function fetchPage(append: boolean) {
  if (append) {
    if (!nextCursor.value || loadingMore.value) return
    loadingMore.value = true
  } else {
    loading.value = true
    error.value = null
    items.value = []
    selected.value = []
    nextCursor.value = null
  }
  try {
    const query: Record<string, string> = { ...filterQuery(), limit: String(limit) }
    if (append && nextCursor.value) query.cursor = nextCursor.value
    const res = await adminApi<JobListingListResponse>('/admin/job-listings', { query })
    if (!res.ok) {
      error.value = formatAdminApiError(res.status, res.body).message
      return
    }
    const page = res.data?.items ?? []
    nextCursor.value = res.data?.next_cursor ?? null
    items.value = append ? [...items.value, ...page] : page
  } finally {
    loading.value = false
    loadingMore.value = false
  }
}

async function exportFile(format: 'csv' | 'json') {
  exporting.value = true
  exportError.value = null
  const stamp = new Date().toISOString().slice(0, 10)
  const label =
    facebookFilter.value === 'posted'
      ? 'na-facebooku'
      : facebookFilter.value === 'not_posted'
        ? 'nezverejnene-na-facebooku'
        : 'vsetky'
  const res = await adminApiDownload('/admin/job-listings/export', {
    query: { ...filterQuery(), format },
    filename: `jobbie-ponuky-${label}-${stamp}.${format}`,
  })
  if (!res.ok) {
    exportError.value = formatAdminApiError(res.status, res.body).message
  }
  exporting.value = false
}

async function setFacebookPosted(rows: JobListingItem[], posted: boolean) {
  if (rows.length === 0 || marking.value) return
  if (!posted) {
    const ok = await confirm({
      title: 'Zrušiť označenie?',
      message:
        rows.length === 1
          ? `Ponuka „${rows[0]!.title ?? rows[0]!.id}“ sa znova zobrazí medzi nezverejnenými na Facebooku.`
          : `${rows.length} ponúk sa znova zobrazí medzi nezverejnenými na Facebooku.`,
      confirmLabel: 'Zrušiť označenie',
      cancelLabel: 'Späť',
      danger: true,
    })
    if (!ok) return
  }
  marking.value = true
  actionError.value = null
  actionSuccess.value = null
  try {
    const res = await adminApi<{ updated: number; posted: boolean }>('/admin/job-listings/facebook', {
      method: 'POST',
      body: { ids: rows.map((r) => r.id), posted },
    })
    if (!res.ok) {
      actionError.value = formatAdminApiError(res.status, res.body).message
      return
    }
    const n = res.data?.updated ?? rows.length
    actionSuccess.value = posted
      ? `Označené ako zverejnené na Facebooku: ${n}.`
      : `Označenie zrušené: ${n}.`
    await fetchPage(false)
  } finally {
    marking.value = false
  }
}

async function copyLink(row: JobListingItem) {
  try {
    await navigator.clipboard.writeText(row.public_url)
    copiedId.value = row.id
    setTimeout(() => {
      if (copiedId.value === row.id) copiedId.value = null
    }, 1500)
  } catch {
    actionError.value = 'Odkaz sa nepodarilo skopírovať.'
  }
}

let searchTimer: ReturnType<typeof setTimeout> | undefined
watch([cityQuery, searchQuery], () => {
  clearTimeout(searchTimer)
  searchTimer = setTimeout(() => void fetchPage(false), 300)
})
watch([preset, facebookFilter], () => {
  void fetchPage(false)
})

onMounted(() => {
  void fetchPage(false)
})
</script>

<template>
  <div class="admin-page">
    <AdminPageHeader
      title="Export ponúk"
      subtitle="Zverejnené pracovné ponuky na zdieľanie. Po zverejnení na Facebooku ich označte, aby sa nezdieľali dvakrát."
    />

    <section class="admin-section-card">
      <div class="flex flex-wrap items-end gap-4">
        <div class="flex min-w-32 flex-col gap-1">
          <label class="text-xs font-medium text-slate-500">Vytvorené</label>
          <Select
            v-model="preset"
            :options="presetOptions"
            option-label="label"
            option-value="value"
            class="w-full"
          />
        </div>
        <div class="flex min-w-56 flex-col gap-1">
          <label class="text-xs font-medium text-slate-500">Facebook</label>
          <Select
            v-model="facebookFilter"
            :options="facebookOptions"
            option-label="label"
            option-value="value"
            class="w-full"
          />
        </div>
        <div class="flex min-w-40 flex-col gap-1">
          <label class="text-xs font-medium text-slate-500">Mesto</label>
          <InputText v-model="cityQuery" class="w-full" placeholder="napr. Bratislava" />
        </div>
        <div class="flex min-w-56 flex-1 flex-col gap-1">
          <label class="text-xs font-medium text-slate-500">Hľadať</label>
          <InputText v-model="searchQuery" class="w-full" placeholder="Názov ponuky alebo zamestnávateľ" />
        </div>
        <div class="flex flex-wrap items-end gap-2">
          <Button
            :label="exporting ? 'Export…' : 'Export CSV'"
            icon="pi pi-download"
            size="small"
            severity="secondary"
            :loading="exporting"
            @click="exportFile('csv')"
          />
          <Button
            label="Export JSON"
            size="small"
            severity="secondary"
            :loading="exporting"
            @click="exportFile('json')"
          />
        </div>
      </div>
      <p v-if="dateLabel" class="m-0 mt-3 text-sm text-slate-500">
        {{ dateLabel }} · export obsahuje všetky ponuky podľa filtra (max. 10 000).
      </p>
    </section>

    <Message v-if="exportError" severity="error" :closable="false">{{ exportError }}</Message>
    <Message v-if="actionError" severity="error" :closable="false">{{ actionError }}</Message>
    <Message v-if="actionSuccess" severity="success" :closable="false">{{ actionSuccess }}</Message>
    <Message v-if="error" severity="error" :closable="false">{{ error }}</Message>

    <div v-if="loading" class="flex justify-center py-12">
      <ProgressSpinner />
    </div>

    <section v-else class="admin-section-card">
      <div class="mb-3 flex flex-wrap items-center gap-2">
        <span class="text-sm text-slate-500">
          {{ selected.length ? `Vybrané: ${selected.length}` : `Načítané: ${items.length}` }}
        </span>
        <Button
          label="Označiť ako zverejnené na FB"
          icon="pi pi-facebook"
          size="small"
          :disabled="selected.length === 0 || marking"
          :loading="marking"
          @click="setFacebookPosted(selected, true)"
        />
        <Button
          label="Zrušiť označenie"
          size="small"
          severity="secondary"
          outlined
          :disabled="selected.length === 0 || marking"
          @click="setFacebookPosted(selected, false)"
        />
      </div>

      <DataTable
        v-model:selection="selected"
        :value="items"
        data-key="id"
        size="small"
        striped-rows
        class="text-sm"
      >
        <template #empty>
          <span class="text-slate-500">Žiadne ponuky pre zvolený filter.</span>
        </template>
        <Column selection-mode="multiple" header-style="width: 3rem" />
        <Column header="Vytvorené">
          <template #body="{ data: row }">
            <span class="mono">{{ formatAuditTime(row.created_at) }}</span>
          </template>
        </Column>
        <Column header="Ponuka">
          <template #body="{ data: row }">
            <div class="flex min-w-56 flex-col gap-0.5">
              <a
                :href="row.public_url"
                target="_blank"
                rel="noopener noreferrer"
                class="font-medium text-primary-700 hover:underline"
              >{{ row.title || '(bez názvu)' }}</a>
              <span class="text-xs text-slate-500">{{ row.employer_name || '—' }}</span>
              <span class="flex gap-1">
                <Tag v-if="row.is_urgent" value="Urgentné" severity="warn" class="!text-[0.65rem]" />
                <Tag v-if="row.is_featured" value="Topované" severity="info" class="!text-[0.65rem]" />
              </span>
            </div>
          </template>
        </Column>
        <Column header="Mesto">
          <template #body="{ data: row }">{{ row.city || row.location || '—' }}</template>
        </Column>
        <Column header="Mzda">
          <template #body="{ data: row }">{{ formatSalary(row) }}</template>
        </Column>
        <Column header="Facebook">
          <template #body="{ data: row }">
            <div class="flex min-w-40 flex-col gap-1">
              <Tag
                :value="row.facebook_posted ? 'Zverejnené' : 'Nezverejnené'"
                :severity="row.facebook_posted ? 'success' : 'secondary'"
              />
              <span v-if="row.facebook_posted_at" class="mono text-xs text-slate-500">
                {{ formatAuditTime(row.facebook_posted_at) }}
              </span>
            </div>
          </template>
        </Column>
        <Column header="">
          <template #body="{ data: row }">
            <div class="flex flex-wrap justify-end gap-1">
              <Button
                :icon="copiedId === row.id ? 'pi pi-check' : 'pi pi-link'"
                size="small"
                severity="secondary"
                text
                :aria-label="`Kopírovať odkaz na ${row.title ?? 'ponuku'}`"
                :title="copiedId === row.id ? 'Skopírované' : 'Kopírovať odkaz'"
                @click="copyLink(row)"
              />
              <Button
                v-if="!row.facebook_posted"
                label="Označiť"
                size="small"
                severity="secondary"
                outlined
                :disabled="marking"
                @click="setFacebookPosted([row], true)"
              />
              <Button
                v-else
                label="Zrušiť"
                size="small"
                severity="secondary"
                text
                :disabled="marking"
                @click="setFacebookPosted([row], false)"
              />
            </div>
          </template>
        </Column>
      </DataTable>
    </section>

    <div v-if="hasMore && !loading" class="flex justify-center">
      <Button
        :label="loadingMore ? 'Načítavam…' : 'Načítať viac'"
        severity="secondary"
        :loading="loadingMore"
        @click="fetchPage(true)"
      />
    </div>
  </div>
</template>
