import { computed, ref, type Ref } from 'vue'
import { adminApi } from './adminApi'
import { formatAdminApiError } from '../utils/format-admin-api-error'

type CursorPage<T> = { items?: T[]; next_cursor?: string | null; next_offset?: number | null }

/**
 * Paged admin list — keyset (`{ items, next_cursor }` → `?cursor=`) or offset (`{ items, next_offset }`
 * → `?offset=`, used by RPC-backed lists): `reload()` resets, `loadMore()` appends.
 * `query` is read on every request, so filters can be plain refs/computed.
 */
export function useCursorList<T>(path: string | Ref<string>, query: () => Record<string, string>, pageSize = 50) {
  const items = ref<T[]>([]) as Ref<T[]>
  const nextCursor = ref<string | null>(null)
  const nextParam = ref<'cursor' | 'offset'>('cursor')
  const loading = ref(false)
  const loadingMore = ref(false)
  const error = ref<string | null>(null)
  const hasMore = computed(() => Boolean(nextCursor.value))
  let seq = 0

  async function fetchPage(append: boolean) {
    if (append && (!nextCursor.value || loadingMore.value)) return
    const mine = ++seq
    if (append) {
      loadingMore.value = true
    } else {
      loading.value = true
      error.value = null
      nextCursor.value = null
    }
    try {
      const q: Record<string, string> = { ...query(), limit: String(pageSize) }
      if (append && nextCursor.value) q[nextParam.value] = nextCursor.value
      const url = typeof path === 'string' ? path : path.value
      const res = await adminApi<CursorPage<T>>(url, { query: q })
      if (mine !== seq) return // a newer filter change superseded this request
      if (!res.ok) {
        error.value = formatAdminApiError(res.status, res.body).message
        if (!append) items.value = []
        return
      }
      const page = res.data?.items ?? []
      const offset = res.data?.next_offset
      nextParam.value = offset != null ? 'offset' : 'cursor'
      nextCursor.value = offset != null ? String(offset) : (res.data?.next_cursor ?? null)
      items.value = append ? [...items.value, ...page] : page
    } finally {
      if (mine === seq) {
        loading.value = false
        loadingMore.value = false
      }
    }
  }

  return {
    items,
    loading,
    loadingMore,
    error,
    hasMore,
    reload: () => fetchPage(false),
    loadMore: () => fetchPage(true),
  }
}
