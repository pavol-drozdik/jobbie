<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import { RouterLink } from 'vue-router'
import Button from 'primevue/button'
import Column from 'primevue/column'
import DataTable from 'primevue/datatable'
import Message from 'primevue/message'
import SelectButton from 'primevue/selectbutton'
import Tag from 'primevue/tag'
import AdminPageHeader from '../components/layout/AdminPageHeader.vue'
import AdminStatCard from '../components/AdminStatCard.vue'
import { adminApi } from '../composables/adminApi'
import { useCursorList } from '../composables/useCursorList'
import type { CreditsSummaryResponse, DatedCreditUser } from '../types/insights'
import { fmtNum } from '../utils/analytics-format'
import { formatAuditTime } from '../utils/audit-format'
import { formatAdminApiError } from '../utils/format-admin-api-error'
import { profileLabel } from '../utils/money-format'

const data = ref<CreditsSummaryResponse | null>(null)
const error = ref<string | null>(null)
const scope = ref<'past' | '30d' | 'all'>('past')
const scopeOptions = [
  { label: 'Po dátume', value: 'past' as const },
  { label: 'Do 30 dní', value: '30d' as const },
  { label: 'Všetky s dátumom', value: 'all' as const },
]
const sourceLabel: Record<string, string> = {
  purchase: 'Nákup',
  subscription_grant: 'Predplatné',
  free_grant: 'Bezplatné',
  adjustment: 'Úprava adminom',
}

const sources = computed(() =>
  Object.entries(data.value?.summary.by_source ?? {})
    .map(([k, v]) => ({ key: k, label: sourceLabel[k] ?? k, credits: Number(v) }))
    .sort((a, b) => b.credits - a.credits),
)

const dated = useCursorList<DatedCreditUser>('/admin/billing/credits/dated', () => ({ scope: scope.value }))

async function load() {
  const res = await adminApi<CreditsSummaryResponse>('/admin/billing/credits/summary')
  if (!res.ok) {
    error.value = formatAdminApiError(res.status, res.body).message
    return
  }
  error.value = null
  data.value = res.data
}

function isPast(iso: string): boolean {
  return new Date(iso).getTime() <= Date.now()
}

watch(scope, () => void dated.reload())
onMounted(() => {
  void load()
  void dated.reload()
})
</script>

<template>
  <div class="admin-page">
    <AdminPageHeader
      title="Kredity"
      subtitle="Nevyčerpané kredity podľa kreditných lotov. Kredity už neexpirujú; staršie loty však môžu mať dátum platnosti — po ňom sa nedajú minúť, hoci ich zostatok účtu ešte ukazuje. Pohyby konkrétneho účtu nájdete v detaile účtu → Fakturácia."
    />

    <Message v-if="error" severity="error" :closable="false">{{ error }}</Message>
    <div v-if="data" class="grid gap-4 sm:grid-cols-2 xl:grid-cols-4">
      <AdminStatCard
        label="Nevyčerpané kredity"
        :value="fmtNum(data.summary.outstanding_credits)"
        :hint="`Účtov s kreditmi: ${fmtNum(data.summary.outstanding_users)}`"
      />
      <AdminStatCard
        label="Kredity po dátume platnosti"
        :value="fmtNum(data.summary.past_dated_credits)"
        :alert="data.summary.past_dated_credits > 0"
        :hint="`Účtov: ${fmtNum(data.summary.past_dated_users)} — zostatok ich ukazuje, minúť sa nedajú`"
      />
      <AdminStatCard
        label="S dátumom do 30 dní"
        :value="fmtNum(data.summary.dated_30d_credits)"
        :hint="`Všetky platné s dátumom: ${fmtNum(data.summary.dated_credits)}`"
      />
      <AdminStatCard label="Podľa pôvodu" :value="sources[0] ? sourceLabel[sources[0].key] ?? sources[0].key : '—'" hint="Najväčší zdroj nevyčerpaných kreditov">
        <ul class="m-0 mt-2 list-none space-y-0.5 p-0 text-xs text-slate-600">
          <li v-for="s in sources" :key="s.key" class="flex justify-between gap-2">
            <span>{{ s.label }}</span><span class="mono">{{ fmtNum(s.credits) }}</span>
          </li>
        </ul>
      </AdminStatCard>
    </div>

    <section class="admin-section-card">
      <div class="mb-3 flex flex-wrap items-center justify-between gap-3">
        <h2 class="admin-section-title m-0">Loty s dátumom platnosti</h2>
        <SelectButton v-model="scope" :options="scopeOptions" option-label="label" option-value="value" :allow-empty="false" size="small" />
      </div>
      <p class="m-0 mb-3 text-xs text-slate-500">
        „Po dátume“ sú kredity, ktoré zákazník vidí v zostatku, no nemôže ich minúť. Rozhodnite, či ich odpísať, alebo dátum zrušiť — táto obrazovka nič nemení.
      </p>
      <Message v-if="dated.error.value" severity="error" :closable="false">{{ dated.error.value }}</Message>
      <DataTable :value="dated.items.value" :loading="dated.loading.value" data-key="user_id" size="small" striped-rows class="text-sm">
        <template #empty><span class="text-slate-500">Žiadne loty pre zvolený filter.</span></template>
        <Column header="Účet">
          <template #body="{ data: row }">
            <RouterLink :to="`/support/users/${row.user_id}`" class="text-primary-700 hover:underline">{{ profileLabel(row, row.user_id) }}</RouterLink>
          </template>
        </Column>
        <Column header="Kredity s dátumom">
          <template #body="{ data: row }">{{ fmtNum(Number(row.credits_dated)) }}<span class="text-xs text-slate-500"> ({{ row.lots }} lotov)</span></template>
        </Column>
        <Column header="Po dátume">
          <template #body="{ data: row }">
            <span :class="Number(row.credits_past_dated) > 0 ? 'font-semibold text-red-700' : 'text-slate-500'">{{ fmtNum(Number(row.credits_past_dated)) }}</span>
          </template>
        </Column>
        <Column header="Najbližší dátum">
          <template #body="{ data: row }">
            <Tag v-if="isPast(row.next_date)" :value="formatAuditTime(row.next_date)" severity="danger" />
            <span v-else class="mono">{{ formatAuditTime(row.next_date) }}</span>
          </template>
        </Column>
        <Column header="Zostatok účtu">
          <template #body="{ data: row }"><span class="mono">{{ row.balance ?? '—' }}</span></template>
        </Column>
      </DataTable>
      <div v-if="dated.hasMore.value" class="mt-3 flex justify-center">
        <Button label="Načítať viac" severity="secondary" size="small" :loading="dated.loadingMore.value" @click="dated.loadMore()" />
      </div>
    </section>

    <section v-if="data" class="admin-section-card">
      <h2 class="admin-section-title">Najvyššie zostatky</h2>
      <DataTable :value="data.top_holders" data-key="id" size="small" striped-rows class="text-sm">
        <template #empty><span class="text-slate-500">Nikto nemá kredity.</span></template>
        <Column header="Účet">
          <template #body="{ data: row }">
            <RouterLink :to="`/support/users/${row.id}`" class="text-primary-700 hover:underline">{{ profileLabel(row, row.id) }}</RouterLink>
          </template>
        </Column>
        <Column header="Rola"><template #body="{ data: row }"><span class="text-slate-600">{{ row.app_role ?? '—' }}</span></template></Column>
        <Column header="Kredity"><template #body="{ data: row }"><span class="mono font-semibold">{{ fmtNum(row.credits) }}</span></template></Column>
      </DataTable>
    </section>
  </div>
</template>
