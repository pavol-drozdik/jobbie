<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import { useAdminChart } from '../../composables/useAdminChart'
import type { AdminAnalyticsSummary } from '../../types/analytics'
import { fmtNum } from '../../utils/analytics-format'
import { cumulativeSignups, growthPct } from '../../utils/signup-growth'

const props = defineProps<{ summary: AdminAnalyticsSummary }>()

const canvas = ref<HTMLCanvasElement | null>(null)
const { mountLine, destroyAll } = useAdminChart()

const ub = computed(() => props.summary.users_breakdown)
const daily = computed(() => props.summary.timeseries_daily ?? [])

/** Totals need migration 20261212120000; without it the API sends nulls. */
const hasTotals = computed(
  () => ub.value?.total_registered_now != null && ub.value?.registered_before_period != null,
)
const netNew = computed(() => daily.value.reduce((sum, r) => sum + r.signups, 0))
const growth = computed(() => growthPct(ub.value?.registered_before_period ?? 0, netNew.value))
const cumulative = computed(() =>
  cumulativeSignups(daily.value, ub.value?.registered_before_period ?? 0),
)

function renderChart() {
  destroyAll()
  if (!canvas.value || !hasTotals.value || cumulative.value.length === 0) return
  mountLine(
    canvas.value,
    cumulative.value.map((r) => r.day.slice(5)),
    [{ label: 'Registrovaní používatelia', data: cumulative.value.map((r) => r.total) }],
  )
}

onMounted(renderChart)
watch(() => props.summary, renderChart, { flush: 'post' })
</script>

<template>
  <section class="admin-section-card">
    <h2 class="admin-section-title">Používatelia</h2>
    <p v-if="!ub" class="m-0 text-sm text-slate-500">
      Rozpad používateľov nie je k dispozícii.
    </p>
    <template v-else>
      <div class="mb-5 detail-block">
        <h3 class="detail-block-title">Registrovaní používatelia</h3>
        <p v-if="!hasTotals" class="m-0 text-sm text-slate-500">
          Spustite migráciu <code>20261212120000_admin_users_list_and_growth.sql</code>.
        </p>
        <template v-else>
          <div class="flex flex-wrap items-end gap-x-8 gap-y-2">
            <div>
              <p class="m-0 text-3xl font-bold text-slate-900">{{ fmtNum(ub.total_registered_now) }}</p>
              <p class="m-0 text-sm text-slate-500">
                účtov spolu · firmy {{ fmtNum(ub.total_company_now) }} · jednotlivci
                {{ fmtNum(ub.total_individual_now) }}
              </p>
            </div>
            <div>
              <p class="m-0 text-xl font-bold text-slate-900">
                +{{ fmtNum(netNew) }}
                <span v-if="growth != null" class="text-base font-semibold text-emerald-600">
                  (+{{ growth.toLocaleString('sk-SK') }} %)
                </span>
              </p>
              <p class="m-0 text-sm text-slate-500">
                nových v období<span v-if="growth == null"> (pred obdobím 0 účtov)</span>
              </p>
            </div>
          </div>
          <p v-if="daily.length === 0" class="m-0 mt-3 text-sm text-slate-500">
            Žiadne registrácie v období.
          </p>
          <div v-else class="chart-box mt-3">
            <canvas ref="canvas" />
          </div>
        </template>
      </div>

      <div class="analytics-grid-3">
        <div class="detail-block">
          <h3 class="detail-block-title">Registrácie v období</h3>
          <ul class="detail-list">
            <li>
              <span>Firmy</span><strong>{{ fmtNum(ub.signups_company) }}</strong>
            </li>
            <li>
              <span>Jednotlivci</span><strong>{{ fmtNum(ub.signups_individual) }}</strong>
            </li>
          </ul>
        </div>
        <div class="detail-block">
          <h3 class="detail-block-title">Aktivita</h3>
          <p class="m-0 text-xl font-bold text-slate-900">
            {{ fmtNum(ub.active_users_distinct) }}
          </p>
          <p class="m-0 text-sm text-slate-500">unikátnych užívateľov v API logoch (vzorkované)</p>
        </div>
        <div class="detail-block">
          <h3 class="detail-block-title">Účty</h3>
          <ul class="detail-list">
            <li>
              <span>Pozastavené</span><strong>{{ fmtNum(ub.suspended_accounts_now) }}</strong>
            </li>
            <li>
              <span>Zatvorené</span><strong>{{ fmtNum(ub.closed_accounts_now) }}</strong>
            </li>
          </ul>
        </div>
      </div>
    </template>
  </section>
</template>
