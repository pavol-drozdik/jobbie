<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import Column from 'primevue/column'
import DataTable from 'primevue/datatable'
import Message from 'primevue/message'
import Tag from 'primevue/tag'
import { adminApi } from '../../composables/adminApi'
import type { CreditLot } from '../../types/insights'
import { formatAuditTime } from '../../utils/audit-format'
import { formatAdminApiError } from '../../utils/format-admin-api-error'

const props = defineProps<{ userId: string }>()

const lots = ref<CreditLot[]>([])
const loading = ref(true)
const error = ref<string | null>(null)

const sourceLabel: Record<string, string> = {
  purchase: 'Nákup',
  subscription_grant: 'Predplatné',
  free_grant: 'Bezplatné',
  adjustment: 'Úprava adminom',
}

const spendable = computed(() =>
  lots.value
    .filter((l) => l.amount_remaining > 0 && (!l.expires_at || new Date(l.expires_at).getTime() > Date.now()))
    .reduce((s, l) => s + l.amount_remaining, 0),
)
const pastDated = computed(() =>
  lots.value
    .filter((l) => l.amount_remaining > 0 && l.expires_at && new Date(l.expires_at).getTime() <= Date.now())
    .reduce((s, l) => s + l.amount_remaining, 0),
)

function isPast(iso: string | null): boolean {
  return Boolean(iso && new Date(iso).getTime() <= Date.now())
}

onMounted(async () => {
  const res = await adminApi<{ items: CreditLot[] }>(`/admin/users/${props.userId}/credit-lots`)
  loading.value = false
  if (!res.ok) {
    error.value = formatAdminApiError(res.status, res.body).message
    return
  }
  lots.value = res.data?.items ?? []
})
</script>

<template>
  <section class="admin-section-card mt-4">
    <h3 class="admin-section-title">Kreditné loty</h3>
    <p class="m-0 mb-3 text-sm text-slate-500">
      Míňa sa vždy najstarší lot. Spotrebovateľné: <strong>{{ spendable }}</strong>
      <template v-if="pastDated > 0">
        · <span class="font-semibold text-red-700">Po dátume platnosti: {{ pastDated }}</span> (zostatok ich ukazuje, minúť sa nedajú)
      </template>
    </p>
    <Message v-if="error" severity="error" :closable="false">{{ error }}</Message>
    <DataTable :value="lots" :loading="loading" data-key="id" size="small" striped-rows class="text-sm">
      <template #empty><span class="text-slate-500">Účet nemá žiadne kreditné loty.</span></template>
      <Column header="Pripísané">
        <template #body="{ data: row }"><span class="mono">{{ formatAuditTime(row.created_at) }}</span></template>
      </Column>
      <Column header="Pôvod">
        <template #body="{ data: row }">{{ sourceLabel[row.source] ?? row.source }}<span v-if="row.grant_period" class="text-xs text-slate-500"> ({{ row.grant_period }})</span></template>
      </Column>
      <Column header="Zostáva / pôvodne">
        <template #body="{ data: row }"><span class="mono">{{ row.amount_remaining }} / {{ row.amount_initial }}</span></template>
      </Column>
      <Column header="Platnosť">
        <template #body="{ data: row }">
          <Tag v-if="row.expires_at && isPast(row.expires_at) && row.amount_remaining > 0" :value="formatAuditTime(row.expires_at)" severity="danger" />
          <span v-else-if="row.expires_at" class="mono">{{ formatAuditTime(row.expires_at) }}</span>
          <span v-else class="text-slate-500">bez obmedzenia</span>
        </template>
      </Column>
      <Column header="Stripe">
        <template #body="{ data: row }"><span class="mono text-xs text-slate-500">{{ row.payment_intent_id ?? row.stripe_invoice_id ?? '—' }}</span></template>
      </Column>
    </DataTable>
  </section>
</template>
