<template>
  <section
    class="rounded-[20px] bg-white px-6 py-8 shadow-[0_0_0_2px_#10231A,4px_4px_0_2px_#10231A] sm:px-8 sm:py-10"
  >
    <header class="mb-3">
      <div class="flex items-start gap-3">
        <span
          v-if="icon"
          class="flex size-10 shrink-0 items-center justify-center rounded-full bg-marketing-panel text-marketing-green"
        >
          <AppIcon :name="icon" :size="18" />
        </span>
        <div class="min-w-0 flex-1">
          <h2 class="m-0 font-dmSans text-[20px] font-extrabold leading-tight text-black">
            {{ title }}
          </h2>
          <p v-if="description" class="mt-2 font-dmSans text-[14px] leading-relaxed text-black/60">
            {{ description }}
          </p>
        </div>
      </div>
    </header>
    <div class="divide-y divide-black/[0.06]">
      <slot />
    </div>
  </section>
</template>

<script setup lang="ts">
import type { AppIconName } from '~/utils/app-icons'

defineProps<{
  title: string
  description?: string
  icon?: AppIconName
}>()
</script>
