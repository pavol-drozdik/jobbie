<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { useRouter } from 'vue-router'
import { adminApi } from '../../composables/adminApi'
import type { SearchHit } from '../../types/ops'
import { formatAdminApiError } from '../../utils/format-admin-api-error'

const router = useRouter()
const term = ref('')
const hits = ref<SearchHit[]>([])
const open = ref(false)
const loading = ref(false)
const error = ref<string | null>(null)
const stripeRestricted = ref(false)
const active = ref(0)
const input = ref<HTMLInputElement | null>(null)
let seq = 0
let timer: ReturnType<typeof setTimeout> | undefined

const kindIcon: Record<SearchHit['kind'], string> = {
  user: 'pi pi-user',
  job: 'pi pi-briefcase',
  company_ad: 'pi pi-megaphone',
  invoice: 'pi pi-file',
  webhook: 'pi pi-bolt',
}

const showPanel = computed(() => open.value && term.value.trim().length >= 2)

async function search(q: string) {
  const mine = ++seq
  loading.value = true
  const res = await adminApi<{ items: SearchHit[]; stripe_restricted?: boolean }>('/admin/search', { query: { q } })
  if (mine !== seq) return
  loading.value = false
  if (!res.ok) {
    error.value =
      res.status === 403
        ? 'Vyhľadávanie je dostupné pre podporu a super admina.'
        : formatAdminApiError(res.status, res.body).message
    hits.value = []
    return
  }
  error.value = null
  hits.value = res.data?.items ?? []
  stripeRestricted.value = Boolean(res.data?.stripe_restricted)
  active.value = 0
}

watch(term, (t) => {
  clearTimeout(timer)
  const q = t.trim()
  if (q.length < 2) {
    hits.value = []
    loading.value = false
    return
  }
  timer = setTimeout(() => void search(q), 250)
})

function go(hit: SearchHit | undefined) {
  if (!hit) return
  open.value = false
  term.value = ''
  input.value?.blur()
  void router.push(hit.to)
}

function onKey(e: KeyboardEvent) {
  if (e.key === 'ArrowDown') {
    e.preventDefault()
    active.value = Math.min(active.value + 1, hits.value.length - 1)
  } else if (e.key === 'ArrowUp') {
    e.preventDefault()
    active.value = Math.max(active.value - 1, 0)
  } else if (e.key === 'Enter') {
    e.preventDefault()
    go(hits.value[active.value])
  } else if (e.key === 'Escape') {
    open.value = false
    input.value?.blur()
  }
}

/** Ctrl+K / ⌘K focuses the search from anywhere. */
function onGlobalKey(e: KeyboardEvent) {
  if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k') {
    e.preventDefault()
    input.value?.focus()
    open.value = true
  }
}

onMounted(() => window.addEventListener('keydown', onGlobalKey))
onBeforeUnmount(() => {
  window.removeEventListener('keydown', onGlobalKey)
  clearTimeout(timer)
})
</script>

<template>
  <div class="relative w-full max-w-md">
    <label for="admin-global-search" class="sr-only">Hľadať účet, inzerát alebo Stripe ID</label>
    <span class="pi pi-search pointer-events-none absolute left-3 top-1/2 -translate-y-1/2 text-xs text-slate-400" aria-hidden="true" />
    <input
      id="admin-global-search"
      ref="input"
      v-model="term"
      type="search"
      autocomplete="off"
      placeholder="E-mail, meno, inzerát, UUID, cus_/pi_/in_…  (Ctrl+K)"
      class="w-full rounded-lg border border-slate-200 bg-slate-50 py-1.5 pl-8 pr-3 text-sm text-slate-900 outline-none focus:border-primary-500 focus:bg-white focus:ring-2 focus:ring-primary-100"
      role="combobox"
      :aria-expanded="showPanel"
      aria-controls="admin-global-search-results"
      @focus="open = true"
      @blur="open = false"
      @keydown="onKey"
    />
    <div
      v-if="showPanel"
      id="admin-global-search-results"
      role="listbox"
      class="absolute left-0 right-0 top-full z-50 mt-1 max-h-96 overflow-auto rounded-lg border border-slate-200 bg-white py-1 shadow-lg"
    >
      <p v-if="loading && !hits.length" class="m-0 px-3 py-2 text-sm text-slate-500">Hľadám…</p>
      <p v-else-if="error" class="m-0 px-3 py-2 text-sm text-red-700">{{ error }}</p>
      <p v-else-if="stripeRestricted" class="m-0 px-3 py-2 text-sm text-slate-500">Stripe ID môže vyhľadávať len super admin.</p>
      <p v-else-if="!hits.length" class="m-0 px-3 py-2 text-sm text-slate-500">Nič sa nenašlo.</p>
      <button
        v-for="(h, i) in hits"
        :key="`${h.kind}:${h.id}:${i}`"
        type="button"
        role="option"
        :aria-selected="i === active"
        class="flex w-full cursor-pointer items-start gap-3 border-0 px-3 py-2 text-left"
        :class="i === active ? 'bg-primary-50' : 'bg-transparent hover:bg-slate-50'"
        @mousedown.prevent="go(h)"
        @mouseenter="active = i"
      >
        <span :class="kindIcon[h.kind]" class="mt-0.5 text-sm text-slate-400" aria-hidden="true" />
        <span class="min-w-0">
          <span class="block truncate text-sm font-medium text-slate-900">{{ h.title || 'Bez názvu' }}</span>
          <span v-if="h.subtitle" class="block truncate text-xs text-slate-500">{{ h.subtitle }}</span>
        </span>
      </button>
    </div>
  </div>
</template>
