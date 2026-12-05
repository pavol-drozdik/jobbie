<template>
  <section
    class="mt-24 flex w-full flex-col items-center bg-marketing-green px-5 pb-20 pt-20 text-center sm:px-8 marketing:pb-28 marketing:pt-28 marketing:mt-[150px]"
  >
    <h2 class="font-dmSans text-[32px] font-extrabold leading-[1.1] text-white marketing:text-[52px] marketing:leading-[1.05] marketingXl:text-[60px] marketingXl:leading-[60px]">
      {{ S.homeDownloadTitle }}
    </h2>
    <p class="mb-6 mt-0 pt-6 max-w-[46ch] font-dmSans text-[17px] font-medium leading-relaxed text-white/80 marketing:text-2xl marketingXl:text-[28px]">
      {{ S.homeDownloadLead }}
    </p>
    <p
      class="my-4 inline-flex items-center justify-center rounded-full border-2 border-jobbie-pink bg-jobbie-pink px-5 py-2.5 font-dmSans text-base font-bold text-jobbie-ink marketing:text-lg"
      role="status"
    >
      {{ S.homeDownloadStatus }}
    </p>
  </section>
  <section class="mt-24 flex w-full flex-col items-center marketing:mt-[150px]">
    <div class="box-border w-full max-w-[1280px] px-5 sm:px-8 marketing:px-12">
      <h2 class="mt-0 text-center font-dmSans text-[32px] font-extrabold leading-[1.1] text-black marketing:text-[52px] marketing:leading-[1.05] marketingXl:mb-5 marketingXl:text-[60px] marketingXl:leading-[60px]">
        Z nášho<span class="text-marketing-green"> blogu</span>
      </h2>
    </div>
    <div class="mt-10 box-border grid w-full max-w-[1280px] grid-cols-1 items-stretch gap-7 marketing:mt-14 px-5 sm:px-8 marketing:px-12 marketing:grid-cols-3">
      <BlogPostCard
        v-for="post in homeBlogPosts"
        :key="post.id"
        :post="post"
        variant="home"
      />
    </div>
    <NuxtLink
      to="/blog"
      class="mt-8 self-center px-4 py-2.5 font-dmSans text-xl font-bold text-marketing-green underline decoration-2 underline-offset-4"
    >
      Všetky články
    </NuxtLink>
  </section>
  <section class="mt-24 flex w-full flex-col items-center marketing:mt-[150px]">
    <div class="flex w-full max-w-[1280px] flex-col items-stretch gap-10 px-5 sm:px-8 marketing:gap-12 marketing:px-12">
      <h2 class="mt-0 text-center font-dmSans text-[32px] font-extrabold leading-[1.1] text-black marketing:text-[52px] marketing:leading-[1.05] marketingXl:mb-5 marketingXl:text-[60px] marketingXl:leading-[60px]">
        Často kladené <span class="text-marketing-green">otázky</span>
      </h2>
      <div
        class="mx-[10px] flex w-fit max-w-full flex-wrap items-center justify-center self-center rounded-[999px] bg-white p-1.5 shadow-[0_0_0_2px_#10231A,4px_4px_0_2px_#10231A] marketing:rounded-full"
        role="tablist"
        aria-label="Rola"
      >
        <button
          v-for="tab in carouselTabs"
          :key="`faq-${tab.role}`"
          type="button"
          role="tab"
          :aria-selected="carouselRole === tab.role"
          class="m-1 is-clickable whitespace-nowrap rounded-full border-none px-3 py-2 font-dmSans text-[15px] font-bold transition-[background-color,color] duration-200 max-[600px]:px-3 max-[600px]:py-2 marketing:m-[5px] marketing:px-5 marketing:py-2.5 marketing:text-[22px] aria-selected:bg-marketing-green aria-selected:text-white"
          :class="carouselRole === tab.role ? 'bg-marketing-green text-white' : 'bg-transparent text-black'"
          @click="emit('select-role', tab.role)"
        >
          {{ tab.label }}
        </button>
      </div>
      <div class="mx-auto flex w-full max-w-[920px] flex-col gap-4">
        <div
          v-for="(item, i) in faqItems"
          :key="`${carouselRole}-${i}`"
          class="w-full overflow-hidden rounded-[14px] bg-white shadow-[0_0_0_2px_#10231A,4px_4px_0_2px_#10231A]"
        >
          <button
            type="button"
            class="flex w-full is-clickable items-center justify-between gap-4 border-none bg-transparent px-5 py-5 text-left marketing:px-8 marketing:py-6"
            :aria-expanded="openFaqIndex === i"
            :aria-controls="`home-faq-panel-${carouselRole}-${i}`"
            :id="`home-faq-trigger-${carouselRole}-${i}`"
            @click="emit('toggle-faq', i)"
          >
            <span class="font-dmSans text-[17px] font-bold text-black marketing:text-[22px]">{{ item.question }}</span>
            <span
              class="flex size-9 min-w-9 items-center justify-center rounded-full bg-marketing-panel text-[28px] font-normal leading-none text-marketing-green transition-transform duration-150"
              :class="{ 'rotate-45': openFaqIndex === i }"
              aria-hidden="true"
            >+</span>
          </button>
          <div
            v-show="openFaqIndex === i"
            :id="`home-faq-panel-${carouselRole}-${i}`"
            role="region"
            class="overflow-hidden px-5 marketing:px-8"
            :aria-labelledby="`home-faq-trigger-${carouselRole}-${i}`"
          >
            <p class="m-0 max-w-[68ch] pb-5 text-base font-medium leading-relaxed text-black/[0.78] marketing:pb-7 marketing:text-xl">{{ item.answer }}</p>
          </div>
        </div>
      </div>
    </div>
  </section>
  <section class="mt-24 flex w-full flex-col items-center pb-16 marketing:mt-[150px]">
    <div class="box-border flex w-full max-w-[1280px] flex-col gap-10 px-5 sm:px-8 marketing:px-12 marketing:flex-row marketing:items-center marketing:gap-24">
      <div class="w-full pb-4 md:block marketing:w-1/2">
        <HomeFeatureIllustration variant="newsletter" />
      </div>
      <div class="w-full marketing:w-1/2">
        <h2 class="mt-0 font-dmSans text-[32px] font-extrabold leading-[1.1] text-black marketing:text-[52px] marketing:leading-[1.05] marketingXl:text-[60px] marketingXl:leading-[60px]">
          Novinky zo <span class="text-marketing-green">sveta práce</span>
        </h2>
        <form class="flex w-full flex-col items-start" @submit.prevent="handleNewsletterSubmit">
          <input
            v-model="newsletterName"
            type="text"
            name="newsletter-name"
            autocomplete="name"
            :placeholder="S.homeNewsletterPlaceholderName"
            :aria-label="`${S.firstName}, voliteľné`"
            class="addjob-input cv-field mb-3 mt-8 w-full max-w-[420px]"
          >
          <input
            v-model="newsletterEmail"
            type="email"
            name="newsletter-email"
            autocomplete="email"
            required
            :placeholder="S.homeNewsletterPlaceholderEmail"
            :aria-label="`${S.email}, ${S.required}`"
            class="addjob-input cv-field mb-4 w-full max-w-[420px]"
          >
          <div class="mb-6 mt-1 flex max-w-[420px] items-start gap-3 font-dmSans text-base font-medium leading-relaxed text-black/80 marketing:text-lg">
            <AppCheckbox
              id="newsletter-gdpr"
              v-model="newsletterGdpr"
              required
            />
            <label for="newsletter-gdpr">{{ S.homeNewsletterGdprLabel }}</label>
          </div>
          <button
            type="submit"
            :disabled="phase === 'loading'"
            class="is-clickable rounded-full border-none bg-marketing-green px-5 py-2.5 font-dmSans text-lg font-bold text-white disabled:is-disabled-cursor disabled:opacity-60"
          >
            {{ phase === 'loading' ? S.newsletterSubscribeSubmitting : S.homeNewsletterSubmit }}
          </button>
          <p
            v-if="phase === 'error'"
            class="mb-0 mt-3 max-w-[420px] text-left font-dmSans text-base font-semibold text-red-700"
            role="alert"
          >
            {{ S.newsletterSubscribeError }}
          </p>
        </form>
      </div>
    </div>
  </section>
</template>

<script setup lang="ts">
import { onMounted, ref, watch } from 'vue'
import type { BlogListItem } from '~/composables/useBlog'
import type { HomeDesignCarouselRole } from '~/utils/home-design-carousel'
import BlogPostCard from '~/components/blog/BlogPostCard.vue'
import { S } from '~/utils/strings'

const { fetchList } = useBlog()
const homeBlogPosts = ref<BlogListItem[]>([])

onMounted(async () => {
  const data = await fetchList({ limit: 3 })
  if (!data) return
  const merged = [
    ...(data.featured ? [data.featured] : []),
    ...data.items,
  ]
  const seen = new Set<string>()
  homeBlogPosts.value = merged.filter((p) => {
    if (seen.has(p.id)) return false
    seen.add(p.id)
    return true
  }).slice(0, 3)
})

defineProps<{
  carouselTabs: readonly { role: HomeDesignCarouselRole; label: string }[]
  carouselRole: HomeDesignCarouselRole
  faqItems: readonly { question: string; answer: string }[]
  openFaqIndex: number | null
}>()

const emit = defineEmits<{
  'select-role': [role: HomeDesignCarouselRole]
  'toggle-faq': [index: number]
}>()

const newsletterName = ref('')
const newsletterEmail = ref('')
const newsletterGdpr = ref(false)
const { phase, submit, resetPhase } = useNewsletterSubscribe()

watch(newsletterEmail, () => {
  if (phase.value === 'error') {
    resetPhase()
  }
})

async function handleNewsletterSubmit(): Promise<void> {
  if (!newsletterGdpr.value) {
    return
  }
  const ok = await submit({
    email: newsletterEmail.value,
    name: newsletterName.value,
    consent: true,
  })
  if (ok) {
    newsletterName.value = ''
    newsletterEmail.value = ''
    newsletterGdpr.value = false
  }
}
</script>
