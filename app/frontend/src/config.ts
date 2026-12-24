// Runtime configuration, loaded from /config.json so one build works in every environment.

export type Provider = 'Google' | 'Facebook' | 'SignInWithApple' | 'LoginWithAmazon'

export interface DevConfig {
  mode: 'dev'
}

export interface CognitoConfig {
  mode: 'cognito'
  region: string
  userPoolId: string
  clientId: string
  /** Hosted UI base URL, e.g. https://climb-pictorlabs-dev.auth.us-east-1.amazoncognito.com */
  cognitoDomain: string
  providers: Provider[]
  allowEmail: boolean
}

export type AppConfig = DevConfig | CognitoConfig

export async function loadConfig(): Promise<AppConfig> {
  const res = await fetch('/config.json', { cache: 'no-store' })
  if (!res.ok) throw new Error(`config.json: HTTP ${res.status}`)
  const cfg = (await res.json()) as AppConfig
  if (cfg.mode !== 'dev' && cfg.mode !== 'cognito') throw new Error('config.json: unknown mode')
  return cfg
}

export const PROVIDER_LABEL: Record<Provider, string> = {
  Google: 'Google',
  Facebook: 'Facebook',
  SignInWithApple: 'Apple',
  LoginWithAmazon: 'Amazon',
}
