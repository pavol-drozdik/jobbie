export interface AdminApiBootstrapStatus {
  state: 'idle' | 'starting' | 'healthy' | 'failed'
  logTail: string
  missingEnvKeys: string[]
  exitCode: number | null
  envPath: string | null
  userDataPath?: string
  isPackaged?: boolean
}

export interface AdminUpdateCheckResult {
  available: boolean
  current: string
  version?: string
  error?: string
}

export interface JobbieAdminBridge {
  platform: string
  /** Local admin API origin chosen by the desktop shell (port may fall back from 3099). */
  apiBaseUrl?: string
  appVersion?: string
  getApiBootstrapStatus: () => Promise<AdminApiBootstrapStatus>
  openUserDataFolder: () => Promise<string>
  checkForUpdates?: () => Promise<AdminUpdateCheckResult>
  installUpdate?: () => Promise<void>
}

declare global {
  interface Window {
    jobbieAdmin?: JobbieAdminBridge
  }
}

export {}
