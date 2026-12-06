<script setup lang="ts">
import { onMounted, ref, watch } from 'vue'
import { RouterLink } from 'vue-router'
import Button from 'primevue/button'
import Column from 'primevue/column'
import DataTable from 'primevue/datatable'
import InputText from 'primevue/inputtext'
import Message from 'primevue/message'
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
import { useConfirm } from '../composables/useConfirm'
import { useCursorList } from '../composables/useCursorList'
import type { AuthSecurityEventRow, LoginLockoutRow, SecuritySummary } from '../types/security'
import { fmtNum } from '../utils/analytics-format'
import { formatAuditTime } from '../utils/audit-format'
import { formatAdminApiError } from '../utils/format-admin-api-error'
import { userAgentLabel } from '../utils/user-agent-label'

const { confirm } = useConfirm()

const tab = ref<'events' | 'lockouts'>('events')
const summary = ref<SecuritySummary | null>(null)
const summaryError = ref<string | null>(null)

const result = ref<'failed' | 'success' | 'all'>('failed')
const emailQuery = ref('')
const ipQuery = ref('')
const lockoutScope = ref<'locked' | 'all'>('locked')
const actionMessage = ref<string | null>(null)
const actionError = ref<string | null>(null)
const unlocking = ref<string | null>(null)

const resultOptions = [
  { label: 'Neúspešné', value: 'failed' as const },
  { label: 'Úspešné', value: 'success' as const },
  { label: 'Všetky', value: 'all' as const },
]
const lockoutOptions = [
  { label: 'Práve zablokované', value: 'locked' as const },
  { label: 'Všetky s neúspešnými pokusmi', value: 'all' as const },
]

const events = useCursorList<AuthSecurityEventRow>('/admin/security/events', () => {
  const q: Record<string, string> = {}
  if (result.value !== 'all') q.result = result.value
  if (emailQuery.value.trim()) q.email = emailQuery.value.trim()
  if (ipQuery.value.trim()) q.ip = ipQuery.value.trim()
  return q
})
const lockouts = useCursorList<LoginLockoutRow>('/admin/security/lockouts', (): Record<string, string> =>
  lockoutScope.value === 'all' ? { all: '1' } : {},
)

async function loadSummary() {
  const res = await adminApi<SecuritySummary>('/admin/security/summary')
  if (!res.ok) {
    summaryError.value = formatAdminApiError(res.status, res.body).message
    return
  }
  summaryError.value = null
  summary.value = res.data
}

function isLocked(row: LoginLockoutRow): boolean {
  return Boolean(row.locked_until && new Date(row.locked_until).getTime() > Date.now())
}

async function unlock(row: LoginLockoutRow) {
  const ok = await confirm({
    title: 'Odblokovať prihlásenie?',
    message: `Vynuluje počítadlo neúspešných pokusov pre ${row.email_normalized}. Urobte to len ak ste overili, že ide o majiteľa účtu.`,
    confirmLabel: 'Odblokovať',
    cancelLabel: 'Späť',
  })
  if (!ok) return
  unlocking.value = row.email_normalized
  actionMessage.value = null
  actionError.value = null
  const res = await adminApi('/admin/security/lockouts/unlock', { method: 'POST', body: { email: row.email_normalized } })
  unlocking.value = null
  if (!res.ok) {
    actionError.value = formatAdminApiError(res.status, res.body).message
    return
  }
  actionMessage.value = `Odblokované: ${row.email_normalized}.`
  void lockouts.reload()
  void loadSummary()
}

function showEventsFor(email: string) {
  emailQuery.value = email
  result.value = 'all'
  tab.value = 'events'
}

function metaText(m: Record<string, unknown> | null): string {
  if (!m) return ''
  return Object.entries(m)
    .filter(([, v]) => v != null && v !== '' && typeof v !== 'object')
    .map(([k, v]) => `${k}: ${String(v)}`)
    .join(' · ')
}

let timer: ReturnType<typeof setTimeout> | undefined
watch([emailQuery, ipQuery], () => {
  clearTimeout(timer)
  timer = setTimeout(() => void events.reload(), 300)
})
watch(result, () => void events.reload())
watch(lockoutScope, () => void lockouts.reload())

let lockoutsLoaded = false
watch(tab, (t) => {
  if (t === 'lockouts' && !lockoutsLoaded) {
    lockoutsLoaded = true
    void lockouts.reload()
  }
})

onMounted(() => {
  void loadSummary()
  void events.reload()
})
</script>

<template>
  <div class="admin-page">
    <AdminPageHeader
      title="Bezpečnosť"
      subtitle="Prihlasovanie do aplikácie: neúspešné pokusy, zablokované e-maily (5 pokusov → 30 min) a odblokovanie. Relácie konkrétneho účtu nájdete v detaile účtu → Relácie."
    />

    <Message v-if="summaryError" severity="error" :closable="false">{{ summaryError }}</Message>
    <div v-if="summary" class="grid gap-4 sm:grid-cols-2 xl:grid-cols-4">
      <AdminStatCard
        label="Neúspešné prihlásenia (24 h)"
        :value="fmtNum(summary.failed_logins_24h)"
        :hint="`7 dní: ${fmtNum(summary.failed_logins_7d)}`"
      />
      <AdminStatCard label="Úspešné prihlásenia (24 h)" :value="fmtNum(summary.successful_logins_24h)" />
      <AdminStatCard
        label="Zablokované e-maily"
        :value="fmtNum(summary.locked_accounts)"
        :alert="summary.locked_accounts > 0"
        hint="Práve teraz, po 5 neúspešných pokusoch"
      />
      <AdminStatCard label="Aktívne relácie (24 h)" :value="fmtNum(summary.active_api_sessions_24h)" hint="Relácie API používané za posledný deň" />
    </div>

    <Message v-if="actionMessage" severity="success" :closable="false">{{ actionMessage }}</Message>
    <Message v-if="actionError" severity="error" :closable="false">{{ actionError }}</Message>

    <Tabs v-model:value="tab">
      <TabList>
        <Tab value="events">Prihlásenia</Tab>
        <Tab value="lockouts">Blokovania</Tab>
      </TabList>
      <TabPanels>
        <TabPanel value="events">
          <div class="mb-3 flex flex-wrap items-end gap-4">
            <div class="flex min-w-40 flex-col gap-1">
              <label class="text-xs font-medium text-slate-500">Výsledok</label>
              <Select v-model="result" :options="resultOptions" option-label="label" option-value="value" />
            </div>
            <div class="flex min-w-56 flex-col gap-1">
              <label class="text-xs font-medium text-slate-500">E-mail obsahuje</label>
              <InputText v-model="emailQuery" placeholder="napr. @firma.sk" />
            </div>
            <div class="flex min-w-40 flex-col gap-1">
              <label class="text-xs font-medium text-slate-500">IP adresa</label>
              <InputText v-model="ipQuery" placeholder="presná IP" />
            </div>
          </div>
          <Message v-if="events.error.value" severity="error" :closable="false">{{ events.error.value }}</Message>
          <DataTable :value="events.items.value" :loading="events.loading.value" data-key="id" size="small" striped-rows class="text-sm">
            <template #empty><span class="text-slate-500">Žiadne udalosti pre zvolený filter.</span></template>
            <Column header="Čas">
              <template #body="{ data: row }"><span class="mono">{{ formatAuditTime(row.created_at) }}</span></template>
            </Column>
            <Column header="E-mail / účet">
              <template #body="{ data: row }">
                <div class="flex flex-col">
                  <span>{{ row.email_normalized || '—' }}</span>
                  <RouterLink v-if="row.actor_user_id" :to="`/support/users/${row.actor_user_id}`" class="text-xs text-primary-700 hover:underline">detail účtu</RouterLink>
                </div>
              </template>
            </Column>
            <Column header="Udalosť">
              <template #body="{ data: row }">
                <div class="flex flex-wrap items-center gap-1">
                  <Tag :value="row.success === false ? 'Neúspech' : row.success ? 'Úspech' : '—'" :severity="row.success === false ? 'danger' : row.success ? 'success' : 'secondary'" />
                  <span class="mono text-xs text-slate-500">{{ row.event_kind }}</span>
                </div>
                <span class="text-xs text-slate-500">{{ metaText(row.metadata) }}</span>
              </template>
            </Column>
            <Column header="IP">
              <template #body="{ data: row }">
                <button v-if="row.ip" type="button" class="mono cursor-pointer border-0 bg-transparent p-0 text-xs text-primary-700 hover:underline" :title="'Filtrovať podľa IP'" @click="ipQuery = row.ip">{{ row.ip }}</button>
              </template>
            </Column>
            <Column header="Zariadenie">
              <template #body="{ data: row }"><span class="text-xs" :title="row.user_agent ?? ''">{{ userAgentLabel(row.user_agent) }}</span></template>
            </Column>
          </DataTable>
          <div v-if="events.hasMore.value" class="mt-3 flex justify-center">
            <Button label="Načítať viac" severity="secondary" size="small" :loading="events.loadingMore.value" @click="events.loadMore()" />
          </div>
        </TabPanel>

        <TabPanel value="lockouts">
          <div class="mb-3 flex min-w-56 flex-col gap-1 sm:w-72">
            <label class="text-xs font-medium text-slate-500">Zobraziť</label>
            <Select v-model="lockoutScope" :options="lockoutOptions" option-label="label" option-value="value" />
          </div>
          <Message v-if="lockouts.error.value" severity="error" :closable="false">{{ lockouts.error.value }}</Message>
          <DataTable :value="lockouts.items.value" :loading="lockouts.loading.value" data-key="email_normalized" size="small" striped-rows class="text-sm">
            <template #empty><span class="text-slate-500">Nikto nie je zablokovaný.</span></template>
            <Column header="E-mail">
              <template #body="{ data: row }">
                <button type="button" class="cursor-pointer border-0 bg-transparent p-0 text-left text-primary-700 hover:underline" @click="showEventsFor(row.email_normalized)">{{ row.email_normalized }}</button>
              </template>
            </Column>
            <Column header="Neúspešné pokusy" field="failed_count" />
            <Column header="Zablokované do">
              <template #body="{ data: row }">
                <Tag v-if="isLocked(row)" :value="formatAuditTime(row.locked_until)" severity="danger" />
                <span v-else class="text-slate-500">—</span>
              </template>
            </Column>
            <Column header="Posledná IP"><template #body="{ data: row }"><span class="mono text-xs">{{ row.last_failed_ip || '—' }}</span></template></Column>
            <Column header="Naposledy">
              <template #body="{ data: row }"><span class="mono">{{ formatAuditTime(row.updated_at) }}</span></template>
            </Column>
            <Column header="">
              <template #body="{ data: row }">
                <Button label="Odblokovať" size="small" severity="secondary" outlined :loading="unlocking === row.email_normalized" :disabled="unlocking !== null" @click="unlock(row)" />
              </template>
            </Column>
          </DataTable>
          <div v-if="lockouts.hasMore.value" class="mt-3 flex justify-center">
            <Button label="Načítať viac" severity="secondary" size="small" :loading="lockouts.loadingMore.value" @click="lockouts.loadMore()" />
          </div>
        </TabPanel>
      </TabPanels>
    </Tabs>
  </div>
</template>
