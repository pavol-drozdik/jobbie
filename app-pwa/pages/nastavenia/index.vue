<template>
  <div class="mx-auto box-border w-full max-w-[1100px] px-5 pb-20 pt-8 font-dmSans text-black lg:pb-28 lg:pt-14">
    <NuxtLink
      :to="ROUTES.profile"
      class="mb-8 inline-flex items-center gap-1.5 text-[14px] font-semibold text-marketing-green hover:underline"
    >
      <AppIcon name="chevron-left" :size="16" class="opacity-80" />
      {{ S.settingsBackToProfile }}
    </NuxtLink>
    <header class="mb-10 lg:mb-12">
      <h1 class="m-0 font-dmSans text-[28px] font-extrabold leading-tight sm:text-[32px]">
        {{ S.settingsTitle }}
      </h1>
      <p class="mt-3 max-w-2xl font-dmSans text-base leading-relaxed text-black/60">
        {{ S.settingsDashboardDescription }}
      </p>
    </header>
    <div class="grid grid-cols-1 gap-x-4 gap-y-6 sm:grid-cols-2 lg:grid-cols-3 lg:gap-y-8">
      <SettingsDashboardCard
        to="/nastavenia/profil"
        :title="S.settingsCardProfil"
        :description="S.settingsCardProfilDesc"
        icon="user"
      />
      <SettingsDashboardCard
        :to="user?.role === 'company' ? '/nastavenia/firma' : '/nastavenia'"
        :title="S.settingsCardFirma"
        :description="user?.role === 'company' ? S.settingsCardFirmaDesc : S.settingsCardFirmaDisabled"
        icon="building"
        :disabled="user?.role !== 'company'"
      />
      <SettingsDashboardCard
        to="/nastavenia/notifikacie"
        :title="S.settingsCardNotifikacie"
        :description="S.settingsCardNotifikacieDesc"
        icon="bell"
      />
      <SettingsDashboardCard
        to="/nastavenia/bezpecnost"
        :title="S.settingsCardBezpecnost"
        :description="S.settingsCardBezpecnostDesc"
        icon="settings"
      />
      <SettingsDashboardCard
        to="/nastavenia/zariadenia"
        :title="S.settingsCardZariadenia"
        :description="S.settingsCardZariadeniaDesc"
        icon="id-card"
      />
      <SettingsDashboardCard
        v-if="hasBillingWalletAccess"
        to="/nastavenia/fakturacia"
        :title="S.settingsCardFakturacia"
        :description="S.settingsCardFakturaciaDesc"
        icon="currency"
      />
      <SettingsDashboardCard
        v-if="hasBillingWalletAccess"
        to="/nastavenia/kredity"
        :title="S.settingsCardKredity"
        :description="S.settingsCardKredityDesc"
        icon="currency"
      />
      <SettingsDashboardCard
        to="/nastavenia/export-udajov"
        :title="S.settingsCardExportData"
        :description="S.settingsCardExportDataDesc"
        icon="package"
      />
      <SettingsDashboardCard
        to="/nastavenia/nebezpecna-zona"
        :title="S.settingsCardNebezpecna"
        :description="S.settingsCardNebezpecnaDesc"
        icon="triangle-alert"
      />
    </div>
  </div>
</template>

<script setup lang="ts">
import { ROUTES } from '~/utils/app-routes'
import { S } from '~/utils/strings'

definePageMeta({
  layout: 'app',
  middleware: ['auth', 'settings-role-denied-redirect'],
})

const { user } = useAuth()
const { hasBillingWalletAccess } = useBillingAccess()

useHead({ title: () => S.settingsTitle })
</script>
