<template>
  <div class="mx-auto box-border w-full max-w-[900px] px-5 pb-16 pt-6 font-dmSans text-black sm:px-8 lg:pb-24 lg:pt-10">
    <NuxtLink
      :to="backTo"
      class="mb-6 inline-flex items-center gap-1.5 text-[14px] font-semibold text-marketing-green hover:underline"
    >
      <AppIcon name="chevron-left" :size="16" class="opacity-80" />
      {{ backLabel }}
    </NuxtLink>
    <header class="mb-8 lg:mb-10">
      <h1 class="m-0 font-dmSans text-[28px] font-extrabold leading-tight text-black sm:text-[32px]">
        {{ title }}
      </h1>
      <p v-if="description" class="mt-3 max-w-2xl font-dmSans text-base leading-relaxed text-black/60">
        {{ description }}
      </p>
    </header>
    <p
      v-if="flash"
      class="mb-6 rounded-lg border border-marketing-green/25 bg-marketing-mint px-4 py-3 text-sm font-medium text-marketing-green"
    >
      {{ flash }}
    </p>
    <p v-if="error" class="mb-6 text-sm text-red-600">
      {{ error }}
    </p>
    <div
      v-if="contentLayout === 'card'"
      class="rounded-[20px] bg-white px-6 py-8 shadow-[0_0_0_2px_#10231A,4px_4px_0_2px_#10231A] sm:px-10 sm:py-10"
    >
      <slot />
    </div>
    <slot v-else />
  </div>
</template>

<script setup lang="ts">
import { S } from '~/utils/strings'

withDefaults(
  defineProps<{
    title: string
    description?: string
    backLabel?: string
    backTo?: string
    flash?: string | null
    error?: string | null
    /** `card`: single white panel around slot; `stacked`: slot renders its own section cards */
    contentLayout?: 'card' | 'stacked'
  }>(),
  {
    backLabel: () => S.settingsDashboardBack,
    backTo: '/nastavenia',
    description: '',
    flash: null,
    error: null,
    contentLayout: 'card',
  },
)
</script>
