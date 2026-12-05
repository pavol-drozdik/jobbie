<template>
  <div class="mx-auto box-border w-full max-w-[1100px] px-5 pb-20 pt-8 font-dmSans text-black lg:pb-28 lg:pt-14">
    <NuxtLink
      :to="ROUTES.profile"
      class="mb-8 inline-flex items-center gap-1.5 text-[14px] font-semibold text-marketing-green hover:underline"
    >
      <AppIcon name="chevron-left" :size="16" class="opacity-80" />
      {{ S.dashboardBackProfile }}
    </NuxtLink>
    <header class="mb-10 lg:mb-12">
      <h1 class="m-0 font-dmSans text-[28px] font-extrabold leading-tight text-black sm:text-[32px]">
        {{ title }}
      </h1>
      <p v-if="description" class="mt-3 max-w-2xl font-dmSans text-base leading-relaxed text-black/60">
        {{ description }}
      </p>
    </header>
    <div
      class="rounded-[20px] bg-white px-5 py-9 shadow-[0_0_0_2px_#10231A,4px_4px_0_2px_#10231A] sm:px-8 sm:py-11"
    >
      <slot name="role-tabs" />
      <slot />
    </div>
  </div>
</template>

<script setup lang="ts">
import { ROUTES } from '~/utils/app-routes'
import { S } from '~/utils/strings'

defineProps<{
  title: string
  description?: string
}>()
</script>
