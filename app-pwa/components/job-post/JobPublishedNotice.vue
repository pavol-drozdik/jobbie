<template>
  <FacebookGroupCta
    class="mt-6"
    content="po-inzerate"
    :text="S.fbGroupPublishedText"
    :label="S.fbGroupPublishedButton"
    role="status"
  >
    <div class="mt-3 flex flex-col gap-2 sm:flex-row sm:items-center">
      <input
        :value="publicUrl"
        readonly
        type="text"
        :aria-label="S.fbGroupLinkLabel"
        class="h-10 w-full min-w-0 rounded-xl sm:flex-1 border border-black/10 bg-marketing-soft px-3 font-dmSans text-[13px] text-black/70 outline-none focus-visible:border-marketing-abGreen focus-visible:ring-2 focus-visible:ring-marketing-green/20"
        @focus="selectAll"
      >
      <button
        type="button"
        class="inline-flex h-10 shrink-0 items-center justify-center gap-1.5 rounded-full border-[1.5px] border-gray-200 bg-white px-4 text-[14px] font-semibold text-black/70 transition-colors hover:border-marketing-green hover:text-marketing-green focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-marketing-green/40"
        @click="copyLink"
      >
        <AppIcon :name="copied ? 'check-circle' : 'copy'" :size="16" class="shrink-0" />
        <span aria-live="polite">{{ copied ? S.fbGroupLinkCopied : S.fbGroupCopyLink }}</span>
      </button>
    </div>
  </FacebookGroupCta>
</template>

<script setup lang="ts">
import { computed, onBeforeUnmount, ref } from 'vue'
import FacebookGroupCta from '~/components/marketing/FacebookGroupCta.vue'
import { ROUTES } from '~/utils/app-routes'
import { normalizeSiteUrl } from '~/utils/seo-config'
import { S } from '~/utils/strings'

const props = defineProps<{ jobId: string }>()

const requestUrl = useRequestURL()
const config = useRuntimeConfig()

/** Public job page, e.g. https://jobbie.sk/ponuka/<id> (canonical site URL, request origin as fallback). */
const publicUrl = computed(() => {
  const origin = normalizeSiteUrl(String(config.public.siteUrl || '')) || requestUrl.origin
  return `${origin}${ROUTES.jobDetail(props.jobId)}`
})

const copied = ref(false)
let resetTimer: ReturnType<typeof setTimeout> | null = null

function selectAll(event: FocusEvent): void {
  ;(event.target as HTMLInputElement).select()
}

async function copyLink(): Promise<void> {
  try {
    await navigator.clipboard.writeText(publicUrl.value)
  } catch {
    // Clipboard API unavailable (insecure context / denied): fall back to a selected input.
    const input = document.querySelector<HTMLInputElement>('.jobbie-fb-cta input[readonly]')
    input?.select()
    if (!document.execCommand('copy')) return
  }
  copied.value = true
  if (resetTimer) clearTimeout(resetTimer)
  resetTimer = setTimeout(() => {
    copied.value = false
  }, 2000)
}

onBeforeUnmount(() => {
  if (resetTimer) clearTimeout(resetTimer)
})
</script>
