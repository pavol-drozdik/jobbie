export type AdminNavItem = {
  to: string
  label: string
  icon: string
  badge?: boolean
  requiresModeration?: boolean
}

export type AdminNavGroup = {
  id: string
  label?: string
  items: AdminNavItem[]
}

export const adminNavGroups: AdminNavGroup[] = [
  {
    id: 'overview',
    items: [{ to: '/overview', label: 'Prehľad', icon: 'pi pi-home' }],
  },
  {
    id: 'operations',
    label: 'Operácie',
    items: [
      { to: '/support', label: 'Podpora', icon: 'pi pi-headphones' },
      {
        to: '/contract-withdrawals',
        label: 'Odstúpenie od zmluvy',
        icon: 'pi pi-inbox',
      },
      {
        to: '/moderation',
        label: 'Moderácia',
        icon: 'pi pi-flag',
        badge: true,
        requiresModeration: true,
      },
      { to: '/users', label: 'Účty', icon: 'pi pi-users' },
      { to: '/security', label: 'Bezpečnosť', icon: 'pi pi-lock' },
      { to: '/notifications', label: 'Upozornenia', icon: 'pi pi-bell' },
      { to: '/newsletter', label: 'Newsletter', icon: 'pi pi-envelope' },
    ],
  },
  {
    id: 'runtime',
    label: 'Prevádzka',
    items: [
      { to: '/infrastructure', label: 'Infra', icon: 'pi pi-server' },
      { to: '/ops/jobs', label: 'Plánované úlohy', icon: 'pi pi-clock' },
      { to: '/ops/api', label: 'API chyby', icon: 'pi pi-exclamation-triangle' },
      { to: '/ops/uploads', label: 'Uploady', icon: 'pi pi-upload' },
    ],
  },
  {
    id: 'finance',
    label: 'Financie',
    items: [
      { to: '/payments', label: 'Platby', icon: 'pi pi-credit-card' },
      { to: '/subscriptions', label: 'Predplatné a cenník', icon: 'pi pi-tags' },
      { to: '/credits', label: 'Kredity', icon: 'pi pi-wallet' },
      { to: '/promotions', label: 'Propagácie', icon: 'pi pi-star' },
      { to: '/cv-usage', label: 'CV databáza', icon: 'pi pi-id-card' },
    ],
  },
  {
    id: 'data',
    label: 'Dáta',
    items: [
      { to: '/analytics', label: 'Analytics', icon: 'pi pi-chart-bar' },
      { to: '/job-alerts', label: 'E-mailové alerty', icon: 'pi pi-send' },
      { to: '/audit', label: 'Audit', icon: 'pi pi-list-check' },
      { to: '/consent-log', label: 'Cookie súhlas', icon: 'pi pi-shield' },
    ],
  },
  {
    id: 'content',
    label: 'Obsah',
    items: [
      { to: '/blog', label: 'Blog', icon: 'pi pi-book' },
      { to: '/job-listings', label: 'Export ponúk', icon: 'pi pi-file-export' },
      { to: '/registration-promo', label: 'Promo kódy', icon: 'pi pi-ticket' },
    ],
  },
]
