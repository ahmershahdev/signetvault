import { type FormEvent, useEffect, useRef, useState } from 'react'
import { createRoot } from 'react-dom/client'
import { Activity, ArrowDownLeft, ArrowUpRight, Blocks, Check, CircleAlert, Copy, Download, Eye, History as HistoryIcon, Layers3, RefreshCw, Shield, Upload } from 'lucide-react'
import { type Activity as ActivityEntry, type Privacy, type Review, type Status, request } from './api'
import { History } from './History'
import './styles.css'

type Page = 'Overview' | 'Transactions' | 'Privacy' | 'History'
const navigation = [
  { label: 'Overview', Icon: Blocks },
  { label: 'Transactions', Icon: Layers3 },
  { label: 'History', Icon: HistoryIcon },
  { label: 'Privacy', Icon: Eye },
] as const
const number = new Intl.NumberFormat('en-US')
const pageHelp: Record<Page, string> = {
  Overview: 'Receive test bitcoin, sync your wallet, and track when funds become spendable.',
  Transactions: 'Build a payment, review it with your signers, then combine their approvals.',
  History: 'Track confirmations, verified signer approvals, and links between payments and fee bumps.',
  Privacy: 'See which patterns in your wallet history may be visible to an observer.',
}

function download(name: string, value: string) {
  const url = URL.createObjectURL(new Blob([value + '\n'], { type: 'text/plain' }))
  const link = document.createElement('a')
  link.href = url
  link.download = name
  link.click()
  setTimeout(() => URL.revokeObjectURL(url), 1000)
}

function App() {
  const [status, setStatus] = useState<Status>()
  const [page, setPage] = useState<Page>('Overview')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState('')
  const [message, setMessage] = useState('')
  const [address, setAddress] = useState('')
  const [privacy, setPrivacy] = useState<Privacy>()
  const [history, setHistory] = useState<ActivityEntry[]>()
  const [draft, setDraft] = useState('')
  const [partial, setPartial] = useState('')
  const [review, setReview] = useState<Review>()
  const [rate, setRate] = useState('2')
  const [raw, setRaw] = useState('')
  const [broadcastId, setBroadcastId] = useState('')
  const file = useRef<HTMLInputElement>(null)
  const backupFile = useRef<HTMLInputElement>(null)
  const wallet = status?.initialized ? status.wallet : undefined
  const network = wallet?.network ?? (status?.initialized === false ? status.network : undefined)

  function refresh() {
    return request<Status>('status').then(setStatus)
  }

  useEffect(() => { refresh().catch((failure: Error) => setError(failure.message)) }, [])

  async function run(operation: () => Promise<void>) {
    setBusy(true)
    setError('')
    setMessage('')
    try {
      await operation()
    } catch (failure) {
      setError(failure instanceof Error ? failure.message : 'Request failed')
    } finally {
      setBusy(false)
    }
  }

  function select(next: Page) {
    setPage(next)
    setError('')
    setMessage('')
    if (next === 'Privacy' && wallet) {
      void run(async () => setPrivacy(await request<Privacy>('privacy')))
    }
    if (next === 'History' && wallet) {
      void run(async () => setHistory(await request<ActivityEntry[]>('history')))
    }
  }

  async function inspect(psbt: string) {
    setReview(undefined)
    setRaw('')
    setBroadcastId('')
    setReview(await request<Review>('review', { psbt }))
  }

  async function makeDraft(event: FormEvent<HTMLFormElement>, route: string) {
    event.preventDefault()
    const fields = new FormData(event.currentTarget)
    await run(async () => {
      const payload = route === 'build' ? {
        address: fields.get('address'),
        sats: Number(fields.get('sats')),
        sat_vb: Number(rate),
      } : { txid: fields.get('txid'), sat_vb: Number(fields.get('bumpRate')) }
      const result = await request<{ psbt: string }>(route, payload)
      setDraft(result.psbt)
      setPartial('')
      await inspect(result.psbt)
    })
  }

  return <div className="shell">
    <aside className="sidebar">
      <a href="/" className="brand">
        <img className="brand-mark" src="/signetvault-mark.png" width="40" height="40" alt="" />
        <span className="brand-name">Signet<span className="brand-accent">Vault</span></span>
      </a>
      <nav aria-label="Workspace">
        {navigation.map(({ label, Icon }) => <button key={label} className={page === label ? 'nav active' : 'nav'} aria-current={page === label ? 'page' : undefined} onClick={() => select(label)} disabled={busy || (label !== 'Overview' && !wallet)}>
          <Icon size={17} /> {label}
        </button>)}
      </nav>
      <p className="signer-policy"><Shield size={15} aria-hidden="true" /> Any 2 of 3 signers can approve</p>
    </aside>
    <div className="workspace">
      <header className="topbar">
        <span>{page}</span>
        {network && <span className="network"><i /> {network}</span>}
      </header>
      <main>
        <div className="heading">
          <div>
            <h1>{page === 'Overview' ? 'Wallet overview' : page === 'Privacy' ? 'Privacy analysis' : page}</h1>
            <p className="heading-help">{pageHelp[page]}</p>
          </div>
          {wallet && <button className="button" disabled={busy} onClick={() => void run(async () => {
            await request('sync', {})
            await refresh()
            if (page === 'Privacy') setPrivacy(await request<Privacy>('privacy'))
            if (page === 'History') setHistory(await request<ActivityEntry[]>('history'))
            setMessage('Wallet synced')
          })}><RefreshCw size={16} /> Sync wallet</button>}
        </div>
        {error && <div className="notice error" role="alert"><CircleAlert size={17} /> {error}</div>}
        {message && <div className="notice success" role="status"><Check size={17} /> {message}</div>}
        {busy && <div className="loading" role="status">Working…</div>}
        {!status && !error && <p className="muted">Loading wallet…</p>}
        {!status && error && <button className="button" onClick={() => void run(refresh)} disabled={busy}>Retry</button>}
        {status && !wallet && <section className="panel setup">
          <Shield size={25} className="accent" />
          <h2>Set up your vault</h2>
          <p>Each payment needs approval from any two of the three signers.</p>
          <ol className="workflow">
            <li>Each signer runs <code>signetvault keygen signer.key</code> on their own machine.</li>
            <li>Paste the three printed public keys below. Each signer keeps their private key file.</li>
            <li>Create the vault, generate a receive address, and sync after sending it test bitcoin.</li>
          </ol>
          <form onSubmit={(event) => {
            event.preventDefault()
            const fields = new FormData(event.currentTarget)
            void run(async () => {
              await request('init', { keys: [1, 2, 3].map(index => String(fields.get(`key${index}`)).trim()) })
              await refresh()
              setPage('Overview')
            })
          }}>
            {[1, 2, 3].map(index => <label key={index}>Signer {index} public key<input name={`key${index}`} required placeholder="tpub…" spellCheck={false} /></label>)}
            <button className="button primary" disabled={busy}>Create vault <ArrowUpRight size={17} /></button>
          </form>
          <div className="recovery">
            <h3>Restore a vault</h3>
            <p>Import a descriptor backup, then sync to rebuild wallet history.</p>
            <input type="file" accept=".json,application/json" hidden ref={backupFile} onChange={(event) => {
              const selected = event.target.files?.[0]
              event.target.value = ''
              if (selected) void run(async () => {
                const contents: unknown = JSON.parse(await selected.text())
                if (!contents || typeof contents !== 'object' || Array.isArray(contents)) throw new Error('Select a SignetVault JSON backup.')
                await request('restore', contents)
                await refresh()
                setMessage('Vault restored. Sync to rebuild its history.')
              })
            }} />
            <button type="button" className="button" disabled={busy} onClick={() => backupFile.current?.click()}><Upload size={16} /> Import backup</button>
          </div>
        </section>}
        {wallet && page === 'Overview' && <>
          <section className="balance">
            <div className="balance-content">
              <div className="eyeline"><Activity size={16} /> Confirmed balance</div>
              <div className="amount">{number.format(wallet.confirmed_sats)} <span>sats</span></div>
              <div className="balance-actions">
                <button className="button primary" disabled={busy} onClick={() => void run(async () => {
                  const result = await request<{ address: string }>('receive', {})
                  setAddress(result.address)
                })}><ArrowDownLeft size={17} /> Receive</button>
                <button className="button" disabled={busy} onClick={() => select('Transactions')}><ArrowUpRight size={17} /> Send</button>
              </div>
            </div>
            <div className="vault-rings" aria-hidden="true"><div><div><div><Shield size={52} strokeWidth={0.8} /></div></div></div></div>
          </section>
          {address && <section className="panel address">
            <div><h2>Receive address</h2><code>{address}</code></div>
            <button className="button" onClick={() => void run(async () => {
              await navigator.clipboard.writeText(address)
              setMessage('Address copied')
            })}><Copy size={16} /> Copy</button>
          </section>}
          <div className="stats">
            {[
              ['Pending', `${number.format(wallet.pending_sats)} sats`],
              ['Immature', `${number.format(wallet.immature_sats)} sats`],
              ['Unspent outputs', number.format(wallet.utxos)],
              ['Block height', number.format(wallet.height)],
            ].map(([label, value]) => <section className="panel stat" key={label}><span>{label}</span><strong>{value}</strong></section>)}
          </div>
          <section className="panel recovery">
            <h2>Descriptor backup</h2>
            <p>Save the public vault policy and address progress for wallet recovery. Each signer keeps a separate copy of their private key.</p>
            <button className="button" disabled={busy} onClick={() => void run(async () => {
              const backup = await request<object>('backup')
              download('signetvault-descriptors.json', JSON.stringify(backup, null, 2))
            })}><Download size={16} /> Export backup</button>
          </section>
        </>}
        {wallet && page === 'History' && <History entries={history} />}
        {wallet && page === 'Transactions' && <div className="transaction-page">
          <section className="panel">
            <h2>New payment</h2>
            <p>Use a recipient on the selected test network. Estimate the rate for a six-block confirmation target.</p>
            <form onSubmit={(event) => void makeDraft(event, 'build')}>
              <label>Recipient address<input name="address" placeholder={network === 'regtest' ? 'bcrt1…' : 'tb1…'} required spellCheck={false} /></label>
              <div className="form-row">
                <label>Amount (sats)<input name="sats" placeholder="10000" required type="number" min="1" max="2100000000000000" /></label>
                <label>Fee rate (sat/vB)<input placeholder="2" required type="number" min="1" value={rate} onChange={event => setRate(event.target.value)} /></label>
              </div>
              <div className="actions">
                <button className="button primary" disabled={busy}>Build PSBT <ArrowUpRight size={16} /></button>
                <button type="button" className="button" disabled={busy} onClick={() => void run(async () => {
                  const estimate = await request<{ sat_vb: number }>('estimate', { blocks: 6 })
                  setRate(String(estimate.sat_vb))
                  setMessage('Fee rate estimated for six blocks')
                })}>Estimate fee</button>
              </div>
            </form>
          </section>
          <section className="panel">
            <h2>Fee bump</h2>
            <p>Use RBF to replace a pending payment, or CPFP to spend one of its wallet outputs at a higher package fee rate.</p>
            <form onSubmit={(event) => {
              const action = (event.nativeEvent as SubmitEvent).submitter?.getAttribute('value')
              void makeDraft(event, action === 'cpfp' ? 'cpfp' : 'rbf')
            }}>
              <label>Unconfirmed transaction ID<input name="txid" placeholder="64-character transaction ID" required pattern="[a-fA-F0-9]{64}" spellCheck={false} /></label>
              <label>Target rate (sat/vB)<input name="bumpRate" placeholder="8" required type="number" min="1" /></label>
              <div className="actions">
                <button className="button" value="rbf" disabled={busy}>Build RBF replacement</button>
                <button className="button" value="cpfp" disabled={busy}>Build CPFP child</button>
              </div>
            </form>
          </section>
          <section className="panel coordination">
            <h2>PSBT coordination</h2>
            <ol className="workflow">
              <li>Build or import a partially signed Bitcoin transaction (PSBT) and review its destinations, amounts, and fee.</li>
              <li>Export it for two signers. Each signer reviews and signs a copy with their own key.</li>
              <li>Import one signed copy, paste the other, then combine, finalize, and broadcast.</li>
            </ol>
            <label>Active PSBT<textarea value={draft} placeholder="Paste a Base64 PSBT beginning with cHNidP8…" spellCheck={false} onChange={event => {
              setDraft(event.target.value)
              setReview(undefined)
              setRaw('')
              setBroadcastId('')
            }} /></label>
            <div className="actions">
              <input type="file" accept=".psbt,.psbt64,.txt" hidden ref={file} onChange={event => {
                const selected = event.target.files?.[0]
                event.target.value = ''
                if (selected) void run(async () => {
                  const contents = (await selected.text()).trim()
                  setDraft(contents)
                  await inspect(contents)
                })
              }} />
              <button className="button" disabled={busy} onClick={() => file.current?.click()}><Upload size={16} /> Import Base64 file</button>
              <button className="button" disabled={busy || !draft.trim()} onClick={() => void run(() => inspect(draft))}>Review</button>
              <button className="button" disabled={!draft.trim()} onClick={() => download('transaction.psbt', draft)}><Download size={16} /> Export PSBT</button>
            </div>
            <label>Additional signed PSBT<textarea value={partial} placeholder="Paste the second signer’s Base64 PSBT" onChange={event => setPartial(event.target.value)} spellCheck={false} /></label>
            <button className="button" disabled={busy || !draft.trim() || !partial.trim()} onClick={() => void run(async () => {
              const result = await request<{ psbt: string }>('combine', { first: draft, second: partial })
              setDraft(result.psbt)
              setPartial('')
              await inspect(result.psbt)
            })}>Combine signatures</button>
            {review && <div className="review">
              <div className="review-heading"><h3>Transaction review</h3><span className={review.ready ? 'accent' : 'muted'}>{review.ready ? 'Ready to finalize' : 'Awaiting signatures'}</span></div>
              <dl>
                <div><dt>Transaction ID</dt><dd><code>{review.txid}</code></dd></div>
                <div><dt>Fee</dt><dd>{number.format(review.fee_sats)} sats</dd></div>
              </dl>
              <ul className="outputs">{review.outputs.map((output, index) => <li key={index}>
                <div><span>{output.wallet_owned ? 'Vault output' : 'Recipient'}</span><code>{output.destination}</code></div><strong>{number.format(output.sats)} sats</strong>
              </li>)}</ul>
              <div className="signers">{review.signers.map(signer => <div key={signer.fingerprint}>
                <code>{signer.fingerprint}</code><span>{signer.signed_inputs}/{review.inputs} inputs</span>
              </div>)}</div>
              <div className="actions">
                <button className="button primary" disabled={busy || !review.ready} onClick={() => void run(async () => {
                  const result = await request<{ hex: string }>('finalize', { psbt: draft })
                  setRaw(result.hex)
                })}>Finalize</button>
                {raw && <button className="button" onClick={() => download('transaction.hex', raw)}><Download size={16} /> Export transaction</button>}
                <button className="button" disabled={busy || !raw || !!broadcastId} onClick={() => void run(async () => {
                  if (!window.confirm(`Broadcast this transaction on ${network}?`)) return
                  const result = await request<{ txid: string }>('broadcast', { psbt: draft })
                  setBroadcastId(result.txid)
                })}>Broadcast</button>
              </div>
              {broadcastId && <p className="accent" role="status">Broadcast <code>{broadcastId}</code></p>}
            </div>}
          </section>
        </div>}
        {wallet && page === 'Privacy' && <section className="panel privacy">
          <h2>Wallet history</h2>
          {privacy && <p>{number.format(privacy.transactions)} transactions analyzed. Findings describe patterns visible to an observer.</p>}
          {privacy?.findings.length === 0 && <p className="empty"><Eye size={20} /> No privacy findings in synced history.</p>}
          {privacy && privacy.findings.length > 0 && <ul>{privacy.findings.map((finding, index) => <li key={index}>
            <Eye size={17} className="accent" />
            <div><h3>{finding.kind}</h3><p>{finding.detail}</p>{finding.txids.map(txid => <code key={txid}>{txid}</code>)}</div>
          </li>)}</ul>}
        </section>}
      </main>
      <footer className="site-footer">
        <p>© 2026 Syed Ahmer Shah</p>
        <div className="site-footer-links">
          <a href="https://ahmershah.dev/">Owner website <span>ahmershah.dev</span></a>
          <a href="mailto:support@ahmershah.dev">Support email <span>support@ahmershah.dev</span></a>
        </div>
      </footer>
    </div>
  </div>
}

createRoot(document.getElementById('root')!).render(<App />)
