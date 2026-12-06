<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import Button from 'primevue/button'
import Column from 'primevue/column'
import DataTable from 'primevue/datatable'
import Message from 'primevue/message'
import ProgressSpinner from 'primevue/progressspinner'
import Tag from 'primevue/tag'
import { adminApi } from '../../composables/adminApi'
import { useConfirm } from '../../composables/useConfirm'
import type { UserSessions } from '../../types/security'
import { formatAuditTime } from '../../utils/audit-format'
import { formatAdminApiError } from '../../utils/format-admin-api-error'
import { userAgentLabel } from '../../utils/user-agent-label'

const props = defineProps<{ userId: string }>()
const { confirm } = useConfirm()

const data = ref<UserSessions | null>(null)
const loading = ref(true)
const error = ref<string | null>(null)
const revoking = ref(false)
const message = ref<string | null>(null)

const activeCount = computed(() => (data.value?.sessions ?? []).filter((s) => !s.revoked_at).length)

async function load() {
  loading.value = true
  error.value = null
  const res = await adminApi<UserSessions>(`/admin/users/${props.userId}/sessions`)
  loading.value = false
  if (!res.ok) {
    error.value = formatAdminApiError(res.status, res.body).message
    return
  }
  data.value = res.data
}

async function revokeAll() {
  const ok = await confirm({
    title: 'Odhlásiť zo všetkých zariadení?',
    message: `Zruší sa ${activeCount.value} aktívnych relácií. Používateľ sa musí v aplikácii znova prihlásiť. Účet tým nie je zablokovaný.`,
    confirmLabel: 'Odhlásiť všade',
    cancelLabel: 'Späť',
    danger: true,
  })
  if (!ok) return
  revoking.value = true
  message.value = null
  error.value = null
  const res = await adminApi<{ revoked: number }>(`/admin/users/${props.userId}/revoke-sessions`, { method: 'POST' })
  revoking.value = false
  if (!res.ok) {
    error.value = formatAdminApiError(res.status, res.body).message
    return
  }
  message.value = `Zrušené relácie: ${res.data.revoked}.`
  await load()
}

onMounted(load)
</script>

<template>
  <div class="flex flex-col gap-4">
    <div class="flex flex-wrap items-center gap-3">
      <span class="text-sm text-slate-600">Aktívne relácie: <strong>{{ activeCount }}</strong></span>
      <Button
        label="Odhlásiť zo všetkých zariadení"
        icon="pi pi-sign-out"
        size="small"
        severity="danger"
        outlined
        :disabled="activeCount === 0 || revoking"
        :loading="revoking"
        @click="revokeAll"
      />
    </div>
    <Message v-if="message" severity="success" :closable="false">{{ message }}</Message>
    <Message v-if="error" severity="error" :closable="false">{{ error }}</Message>
    <div v-if="loading" class="flex justify-center py-6"><ProgressSpinner /></div>
    <template v-else-if="data">
      <h3 class="detail-block-title">Relácie v aplikácii (API)</h3>
      <DataTable :value="data.sessions" data-key="id" size="small" striped-rows class="text-sm">
        <template #empty><span class="text-slate-500">Žiadne relácie.</span></template>
        <Column header="Zariadenie">
          <template #body="{ data: s }"><span :title="s.user_agent ?? ''">{{ userAgentLabel(s.user_agent) }}</span></template>
        </Column>
        <Column header="IP"><template #body="{ data: s }"><span class="mono text-xs">{{ s.last_ip || '—' }}</span></template></Column>
        <Column header="Naposledy">
          <template #body="{ data: s }"><span class="mono">{{ formatAuditTime(s.last_seen_at) }}</span></template>
        </Column>
        <Column header="Prihlásené">
          <template #body="{ data: s }"><span class="mono">{{ formatAuditTime(s.created_at) }}</span></template>
        </Column>
        <Column header="Stav">
          <template #body="{ data: s }">
            <Tag v-if="s.revoked_at" :value="`Zrušená ${formatAuditTime(s.revoked_at)}`" severity="secondary" />
            <Tag v-else value="Aktívna" severity="success" />
          </template>
        </Column>
      </DataTable>

      <h3 class="detail-block-title">Známe zariadenia</h3>
      <DataTable :value="data.devices" data-key="id" size="small" striped-rows class="text-sm">
        <template #empty><span class="text-slate-500">Žiadne zariadenia.</span></template>
        <Column header="Zariadenie">
          <template #body="{ data: d }"><span :title="d.user_agent ?? ''">{{ userAgentLabel(d.user_agent) }}</span></template>
        </Column>
        <Column header="IP"><template #body="{ data: d }"><span class="mono text-xs">{{ d.last_ip || '—' }}</span></template></Column>
        <Column header="Naposledy">
          <template #body="{ data: d }"><span class="mono">{{ formatAuditTime(d.last_seen) }}</span></template>
        </Column>
        <Column header="Prvýkrát">
          <template #body="{ data: d }"><span class="mono">{{ formatAuditTime(d.created_at) }}</span></template>
        </Column>
      </DataTable>
    </template>
  </div>
</template>
