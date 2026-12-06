<script setup lang="ts">
defineProps<{
  label: string
  value: string
  hint?: string
  /** Highlights a value that needs attention (e.g. failures > 0). */
  alert?: boolean
}>()
</script>

<template>
  <div class="admin-section-card">
    <p class="m-0 text-xs font-semibold uppercase tracking-wide text-slate-500">{{ label }}</p>
    <p class="m-0 mt-2 text-3xl font-bold" :class="alert ? 'text-red-600' : 'text-slate-900'">{{ value }}</p>
    <p v-if="hint" class="m-0 mt-1 text-xs text-slate-500">{{ hint }}</p>
    <slot />
  </div>
</template>
