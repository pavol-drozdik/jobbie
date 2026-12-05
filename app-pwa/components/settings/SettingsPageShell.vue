<template>
  <div class="mx-auto box-border w-full max-w-[900px] px-5 pb-20 pt-8 font-dmSans text-black lg:pb-28 lg:pt-14">
    <NuxtLink
      :to="backTo"
      class="mb-8 inline-flex items-center gap-1.5 text-[14px] font-semibold text-marketing-green hover:underline"
    >
      <AppIcon name="chevron-left" :size="16" class="opacity-80" />
      {{ backLabel }}
    </NuxtLink>
    <header class="mb-10 lg:mb-12">
      <h1 class="m-0 font-dmSans text-[28px] font-extrabold leading-tight text-black sm:text-[32px]">
        {{ title }}
      </h1>
      <p v-if="description" class="mt-3 max-w-2xl font-dmSans text-base leading-relaxed text-black/60">
        {{ description }}
      </p>
    </header>
    <p
      v-if="flash"
      class="mb-6 rounded-lg border border-marketing-green/25 bg-marketing-mint px-3 py-3 text-sm font-medium text-marketing-green"
    >
      {{ flash }}
    </p>
    <p v-if="error" class="mb-6 text-sm text-red-600">
      {{ error }}
    </p>
    <div
      v-if="contentLayout === 'card'"
      class="rounded-[20px] bg-white px-6 py-10 shadow-[0_0_0_2px_#10231A,4px_4px_0_2px_#10231A] sm:px-8 sm:py-12"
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
