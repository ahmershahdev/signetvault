export type Wallet = {
  network: string
  height: number
  confirmed_sats: number
  pending_sats: number
  immature_sats: number
  utxos: number
}

export type Status = { initialized: false; network: string } | { initialized: true; wallet: Wallet }

export type Review = {
  txid: string
  fee_sats: number
  inputs: number
  outputs: { destination: string; sats: number; wallet_owned: boolean }[]
  signers: { fingerprint: string; signed_inputs: number }[]
  ready: boolean
}

export type Privacy = {
  transactions: number
  findings: { kind: string; detail: string; txids: string[] }[]
}

export async function request<T>(route: string, body?: object): Promise<T> {
  const response = await fetch(`/api/${route}`, body === undefined ? {} : {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(body),
  })
  const text = await response.text()
  if (!response.ok) {
    const isJson = response.headers.get('content-type')?.includes('application/json')
    const error = isJson ? JSON.parse(text).error : text
    throw new Error(error || `Request failed (${response.status})`)
  }
  return JSON.parse(text) as T
}
export type Activity = {
  id: string
  status: 'confirmed' | 'pending' | 'submitted' | 'replaced' | 'inactive'
  timestamp: number | null
  confirmations: number
  sent_sats: number
  received_sats: number
  fee_sats: number | null
  verified_approvals: { fingerprint: string; signed_inputs: number }[]
  fee_bump: { kind: 'rbf' | 'cpfp'; parent: string } | null
  replaced_by: string | null
}
