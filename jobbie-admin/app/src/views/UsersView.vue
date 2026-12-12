<script setup lang="ts">
import Button from 'primevue/button'
import Column from 'primevue/column'
import DataTable from 'primevue/datatable'
import InputText from 'primevue/inputtext'
import Message from 'primevue/message'
import ProgressSpinner from 'primevue/progressspinner'
import Select from 'primevue/select'
import Tag from 'primevue/tag'
import { nextTick, onMounted, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { adminApi } from '../composables/adminApi'
import { useConfirm } from '../composables/useConfirm'
import AdminPageHeader from '../components/layout/AdminPageHeader.vue'
import type { AdminUserDetail, AdminUserListItem, AdminUsersPage } from '../types/users'
import { fmtNum } from '../utils/analytics-format'
import { formatAuditTime, shortId } from '../utils/audit-format'

const route = useRoute()
const router = useRouter()
const { confirm } = useConfirm()

const PAGE_SIZE = '25'

const roleOptions = [
  { label: 'Všetky roly', value: '' },
  { label: 'Firmy', value: 'company' },
  { label: 'Jednotlivci', value: 'individual' },
]
const statusOptions = [
  { label: 'Všetky stavy', value: '' },
  { label: 'Aktívne', value: 'active' },
  { label: 'Pozastavené', value: 'suspended' },
  { label: 'Zatvorené', value: 'closed' },
]

const query = ref('')
const roleFilter = ref('')
const statusFilter = ref('')

const rows = ref<AdminUserListItem[]>([])
const total = ref(0)
const nextCursor = ref<string | null>(null)
const listLoading = ref(false)
const listError = ref<string | null>(null)
let listRequest = 0

const selectedId = ref<string | null>(null)
const detail = ref<AdminUserDetail | null>(null)
const detailLoading = ref(false)
const detailEl = ref<HTMLElement | null>(null)

const actionMessage = ref<string | null>(null)
const busyId = ref<string | null>(null)
const suspendReason = ref('')

/** Load the first page (reset) or the next one (append). Stale responses are dropped. */
async function loadList(reset: boolean) {
  const request = ++listRequest
  listLoading.value = true
  listError.value = null
  const params: Record<string, string> = { limit: PAGE_SIZE }
  const q = query.value.trim()
  if (q) params.q = q
  if (roleFilter.value) params.role = roleFilter.value
  if (statusFilter.value) params.status = statusFilter.value
  if (!reset && nextCursor.value) params.cursor = nextCursor.value

  const res = await adminApi<AdminUsersPage>('/admin/users', { query: params })
  if (request !== listRequest) return
  listLoading.value = false
  if (!res.ok) {
    listError.value = res.body.slice(0, 200) || `HTTP ${res.status}`
    if (reset) {
      rows.value = []
      total.value = 0
      nextCursor.value = null
    }
    return
  }
  const page = res.data
  const items = page?.items ?? []
  rows.value = reset ? items : [...rows.value, ...items]
  total.value = page?.total ?? rows.value.length
  nextCursor.value = page?.next_cursor ?? null
}

async function runSearch() {
  await loadList(true)
  if (query.value.trim() && rows.value.length === 1) {
    await selectUser(rows.value[0]!.id)
  }
}

async function selectUser(id: string) {
  selectedId.value = id
  detailLoading.value = true
  actionMessage.value = null
  const res = await adminApi<AdminUserDetail>(`/admin/users/${id}`)
  detailLoading.value = false
  detail.value = res.ok ? (res.data ?? null) : null
  if (!res.ok) {
    actionMessage.value = 'Detail sa nepodarilo načítať.'
  }
  void router.replace({ name: 'users', query: { id } })
  await nextTick()
  detailEl.value?.scrollIntoView({ behavior: 'smooth', block: 'start' })
}

function patchRow(id: string, patch: Partial<AdminUserListItem>) {
  rows.value = rows.value.map((r) => (r.id === id ? { ...r, ...patch } : r))
}

async function setSuspended(id: string, suspend: boolean) {
  const ok = await confirm(
    suspend
      ? {
          title: 'Pozastaviť účet',
          message: `Naozaj pozastaviť účet ${id}?`,
          confirmLabel: 'Pozastaviť',
          danger: true,
        }
      : {
          title: 'Obnoviť účet',
          message: 'Zrušiť pozastavenie tohto účtu?',
          confirmLabel: 'Obnoviť',
        },
  )
  if (!ok) return
  busyId.value = id
  const reason = suspendReason.value.trim()
  const res = await adminApi(`/admin/users/${id}/${suspend ? 'suspend' : 'unsuspend'}`, {
    method: 'POST',
    body: suspend ? { reason: reason || undefined } : undefined,
  })
  busyId.value = null
  if (!res.ok) {
    actionMessage.value = `Chyba: ${res.body.slice(0, 120)}`
    return
  }
  actionMessage.value = suspend ? 'Účet bol pozastavený.' : 'Pozastavenie bolo zrušené.'
  if (suspend) suspendReason.value = ''
  patchRow(id, { account_status: suspend ? 'suspended' : 'active' })
  if (selectedId.value === id) await selectUser(id)
}

function openAudit(id: string) {
  void router.push({ name: 'audit', query: { user_id: id } })
}

function openSupport(id: string) {
  void router.push({ name: 'support-user', params: { id } })
}

async function copyEmail(email: string | null) {
  if (!email) return
  try {
    await navigator.clipboard.writeText(email)
    actionMessage.value = 'E-mail skopírovaný do schránky.'
  } catch {
    actionMessage.value = 'E-mail sa nepodarilo skopírovať.'
  }
}

function statusSeverity(status: string | null): 'success' | 'warn' | 'secondary' {
  if (status === 'active') return 'success'
  if (status === 'suspended') return 'warn'
  return 'secondary'
}

function roleLabel(role: string | null | undefined): string {
  if (role === 'company') return 'Firma'
  if (role === 'individual') return 'Jednotlivec'
  return '—'
}

watch([roleFilter, statusFilter], () => void loadList(true))

watch(
  () => route.query.id,
  (id) => {
    if (typeof id === 'string' && id.trim() && id.trim() !== selectedId.value) {
      query.value = id.trim()
      void selectUser(id.trim())
    }
  },
  { immediate: true },
)

onMounted(() => void loadList(true))
</script>

<template>
  <div class="admin-page">
    <AdminPageHeader
      title="Účty"
      subtitle="Registrovaní používatelia — hľadanie podľa e-mailu, mena alebo UUID"
    />

    <section class="admin-section-card">
      <label for="user-search" class="mb-2 block text-sm font-medium text-slate-700">Hľadať</label>
      <div class="flex flex-wrap gap-2">
        <InputText
          id="user-search"
          v-model="query"
          placeholder="email, meno, UUID…"
          class="min-w-0 flex-1"
          @keydown.enter="runSearch()"
        />
        <Button
          :label="listLoading ? 'Hľadám…' : 'Hľadať'"
          :loading="listLoading"
          @click="runSearch()"
        />
      </div>
      <div class="mt-3 flex flex-wrap items-end gap-3">
        <Select
          v-model="roleFilter"
          :options="roleOptions"
          option-label="label"
          option-value="value"
          aria-label="Filter podľa roly"
          class="w-44"
        />
        <Select
          v-model="statusFilter"
          :options="statusOptions"
          option-label="label"
          option-value="value"
          aria-label="Filter podľa stavu"
          class="w-44"
        />
        <div class="flex min-w-0 flex-1 flex-col gap-1">
          <label for="suspend-reason-users" class="text-xs font-medium text-slate-600">
            Dôvod pozastavenia (voliteľné, pre akciu Pozastaviť)
          </label>
          <InputText id="suspend-reason-users" v-model="suspendReason" class="w-full" />
        </div>
      </div>
      <Message v-if="listError" severity="error" :closable="false" class="mt-3">
        {{ listError }}
      </Message>
    </section>

    <Message v-if="actionMessage" severity="info" :closable="true" @close="actionMessage = null">
      {{ actionMessage }}
    </Message>

    <section class="admin-section-card">
      <h2 class="admin-section-title">Používatelia ({{ fmtNum(total) }})</h2>
      <DataTable
        :value="rows"
        :loading="listLoading && rows.length === 0"
        :row-class="(r: AdminUserListItem) => (r.id === selectedId ? '!bg-slate-100' : '')"
        size="small"
        striped-rows
        data-key="id"
        scrollable
        class="text-sm"
      >
        <Column header="Meno / firma">
          <template #body="{ data: row }">
            {{ row.company_name || row.display_name || shortId(row.id) }}
          </template>
        </Column>
        <Column header="E-mail">
          <template #body="{ data: row }">
            <span class="mono">{{ row.email ?? '—' }}</span>
          </template>
        </Column>
        <Column header="Rola">
          <template #body="{ data: row }">{{ roleLabel(row.role) }}</template>
        </Column>
        <Column header="Stav">
          <template #body="{ data: row }">
            <Tag :value="row.account_status ?? '—'" :severity="statusSeverity(row.account_status)" />
          </template>
        </Column>
        <Column header="Registrácia">
          <template #body="{ data: row }">{{ formatAuditTime(row.created_at) }}</template>
        </Column>
        <Column header="Posledné prihlásenie">
          <template #body="{ data: row }">
            {{ row.last_sign_in_at ? formatAuditTime(row.last_sign_in_at) : '—' }}
          </template>
        </Column>
        <Column header="Akcie" frozen align-frozen="right">
          <template #body="{ data: row }">
            <div class="flex flex-nowrap gap-1">
              <Button
                icon="pi pi-eye"
                size="small"
                severity="secondary"
                text
                rounded
                title="Detail"
                aria-label="Detail"
                @click="selectUser(row.id)"
              />
              <Button
                v-if="row.account_status === 'suspended'"
                icon="pi pi-play"
                size="small"
                severity="success"
                text
                rounded
                title="Obnoviť účet"
                aria-label="Obnoviť účet"
                :loading="busyId === row.id"
                :disabled="!!busyId"
                @click="setSuspended(row.id, false)"
              />
              <Button
                v-else-if="row.account_status === 'active'"
                icon="pi pi-pause"
                size="small"
                severity="danger"
                text
                rounded
                title="Pozastaviť účet"
                aria-label="Pozastaviť účet"
                :loading="busyId === row.id"
                :disabled="!!busyId"
                @click="setSuspended(row.id, true)"
              />
              <Button
                icon="pi pi-list-check"
                size="small"
                severity="secondary"
                text
                rounded
                title="Zobraziť v audite"
                aria-label="Zobraziť v audite"
                @click="openAudit(row.id)"
              />
              <Button
                icon="pi pi-headphones"
                size="small"
                severity="secondary"
                text
                rounded
                title="Podpora (billing / GDPR)"
                aria-label="Podpora"
                @click="openSupport(row.id)"
              />
              <Button
                icon="pi pi-copy"
                size="small"
                severity="secondary"
                text
                rounded
                title="Kopírovať e-mail"
                aria-label="Kopírovať e-mail"
                :disabled="!row.email"
                @click="copyEmail(row.email)"
              />
            </div>
          </template>
        </Column>
        <template #empty>
          <span class="text-slate-500">Žiadne výsledky.</span>
        </template>
      </DataTable>
      <div v-if="nextCursor" class="mt-3 flex justify-center">
        <Button
          label="Načítať ďalšie"
          severity="secondary"
          :loading="listLoading"
          @click="loadList(false)"
        />
      </div>
    </section>

    <section v-if="selectedId" ref="detailEl" class="admin-section-card">
      <h2 class="admin-section-title">Detail</h2>
      <div v-if="detailLoading" class="flex justify-center py-8">
        <ProgressSpinner />
      </div>
      <template v-else-if="detail">
        <dl class="mb-4 grid grid-cols-[120px_1fr] gap-x-3 gap-y-2 text-sm">
          <dt class="font-medium text-slate-600">ID</dt>
          <dd class="mono m-0">{{ detail.id }}</dd>
          <dt class="font-medium text-slate-600">E-mail</dt>
          <dd class="m-0">{{ detail.email ?? '—' }}</dd>
          <dt class="font-medium text-slate-600">Meno</dt>
          <dd class="m-0">{{ detail.display_name ?? '—' }}</dd>
          <dt class="font-medium text-slate-600">Firma</dt>
          <dd class="m-0">{{ detail.company_name ?? '—' }}</dd>
          <dt class="font-medium text-slate-600">Rola / stav</dt>
          <dd class="m-0">{{ detail.app_role ?? '—' }} · {{ detail.account_status ?? '—' }}</dd>
          <dt class="font-medium text-slate-600">Kredity</dt>
          <dd class="m-0">{{ fmtNum(detail.credits) }}</dd>
          <dt class="font-medium text-slate-600">Registrácia</dt>
          <dd class="m-0">{{ detail.created_at }}</dd>
          <dt class="font-medium text-slate-600">Posledné prihlásenie</dt>
          <dd class="m-0">{{ detail.last_sign_in_at ?? '—' }}</dd>
        </dl>
        <div class="flex flex-wrap gap-2">
          <Button
            label="Pozastaviť"
            severity="danger"
            :disabled="!!busyId"
            @click="setSuspended(detail.id, true)"
          />
          <Button
            label="Obnoviť"
            severity="secondary"
            :disabled="!!busyId"
            @click="setSuspended(detail.id, false)"
          />
          <Button label="Zobraziť v audite" severity="secondary" @click="openAudit(detail.id)" />
          <Button
            label="Podpora (billing / GDPR)"
            severity="secondary"
            @click="openSupport(detail.id)"
          />
        </div>
      </template>
    </section>
  </div>
</template>
