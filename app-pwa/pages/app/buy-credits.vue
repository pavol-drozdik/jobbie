<template>
  <div class="app-shell">
    <div class="frame-surface px-3 py-4 marketing:py-6">
      <ProfileBuyCreditsPanel :embedded="false" />
    </div>
  </div>
</template>

<script setup lang="ts">
definePageMeta({ layout: 'app', middleware: ['auth', 'billing-access'] })
</script>
