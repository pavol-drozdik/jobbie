<template>
  <!-- Card: stand-alone panel (after publishing / saving an alert). Subtle: quiet line inside another card. -->
  <div
    v-if="variant === 'card'"
    class="jobbie-fb-cta flex flex-col gap-4 rounded-[20px] bg-white p-5 shadow-card sm:flex-row sm:items-center sm:justify-between sm:gap-6 sm:px-7 sm:py-5"
  >
    <div class="flex min-w-0 flex-1 items-start gap-3.5">
      <span
        class="inline-flex size-10 shrink-0 items-center justify-center rounded-xl bg-marketing-abChipBg text-marketing-abGreen"
        aria-hidden="true"
      >
        <svg class="size-5" viewBox="0 0 24 24" focusable="false">
          <path fill="currentColor" :d="FACEBOOK_GLYPH_PATH" />
        </svg>
      </span>
      <div class="min-w-0 flex-1">
        <p class="m-0 text-[15px] font-semibold leading-snug text-black">{{ text }}</p>
        <slot />
      </div>
    </div>
    <a
      :href="href"
      target="_blank"
      rel="noopener"
      class="inline-flex h-11 w-full shrink-0 items-center justify-center whitespace-nowrap rounded-full bg-marketing-green px-6 text-[15px] font-bold text-white no-underline transition-opacity hover:opacity-90 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-marketing-green/40 sm:w-auto"
    >{{ label }}</a>
  </div>
  <div
    v-else
    class="jobbie-fb-cta flex flex-wrap items-baseline gap-x-2 gap-y-0.5 border-t border-black/[0.07] pt-3 text-[13px] leading-snug text-black/60"
  >
    <span>{{ text }}</span>
    <a
      :href="href"
      target="_blank"
      rel="noopener"
      class="font-semibold text-marketing-green underline underline-offset-2 hover:opacity-75 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-marketing-green/40"
    >{{ label }}</a>
  </div>
</template>

<script setup lang="ts">
import { computed } from 'vue'
import { facebookGroupUrl, type FacebookGroupWebContent } from '~/utils/facebook-group-url'

const props = withDefaults(
  defineProps<{
    /** `utm_content` of this placement. */
    content: FacebookGroupWebContent
    text: string
    label: string
    variant?: 'card' | 'subtle'
  }>(),
  { variant: 'card' },
)

const href = computed(() => facebookGroupUrl({ medium: 'web', content: props.content }))

/** Same glyph as the footer Facebook icon. */
const FACEBOOK_GLYPH_PATH =
  'M12 2.04c-5.5 0-10 4.46-10 10.02 0 5 3.66 9.15 8.44 9.9v-7H7.9v-2.9h2.54V9.85c0-2.51 1.49-3.89 3.78-3.89 1.09 0 2.23.19 2.23.19v2.47h-1.26c-1.24 0-1.63.77-1.63 1.56v1.88h2.78l-.45 2.9h-2.33v7a10 10 0 0 0 8.44-9.9c0-5.56-4.5-10.02-10-10.02z'
</script>
