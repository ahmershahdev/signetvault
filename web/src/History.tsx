import type { Activity } from './api'

const number = new Intl.NumberFormat('en-US')
const statusLabel: Record<Activity['status'], string> = {
  confirmed: 'Confirmed',
  pending: 'Pending',
  submitted: 'Submitted · sync to update',
  replaced: 'Replaced',
  inactive: 'Inactive',
}

export function History({ entries }: { entries: Activity[] | undefined }) {
  return <section className="panel history">
    <h2>Wallet activity</h2>
    <p>Sync to update confirmations. Approvals appear for transactions submitted through this vault.</p>
    {!entries && <p className="muted">Loading activity…</p>}
    {entries?.length === 0 && <p className="muted">Your synced wallet has no transactions yet.</p>}
    {entries && entries.length > 0 && <ol className="history-list">
      {entries.map((entry) => <li key={entry.id} id={entry.id}>
        <div className="history-head">
          <span className="history-status">{statusLabel[entry.status]}{entry.confirmations > 0 && ` · ${entry.confirmations} conf.`}</span>
          {entry.timestamp !== null && <time dateTime={new Date(entry.timestamp * 1000).toISOString()}>
            {new Date(entry.timestamp * 1000).toLocaleString()}
          </time>}
        </div>
        <code className="history-id">{entry.id}</code>
        <div className="history-details">
          {entry.sent_sats > 0 && <span>Wallet inputs <strong>{number.format(entry.sent_sats)} sats</strong></span>}
          {entry.received_sats > 0 && <span>Wallet outputs <strong>{number.format(entry.received_sats)} sats</strong></span>}
          {entry.fee_sats !== null && <span>Fee <strong>{number.format(entry.fee_sats)} sats</strong></span>}
        </div>
        {entry.verified_approvals.length > 0 && <p>
          Verified approvals {entry.verified_approvals.map((approval) => <code className="approval" key={approval.fingerprint} title={`${approval.signed_inputs} signed input(s)`}>{approval.fingerprint}</code>)}
        </p>}
        {entry.fee_bump && <p>{entry.fee_bump.kind === 'rbf' ? 'Replaces' : 'Fee-bumps parent'} <a href={`#${entry.fee_bump.parent}`}><code>{entry.fee_bump.parent}</code></a></p>}
        {entry.replaced_by && <p>Replacement <a href={`#${entry.replaced_by}`}><code>{entry.replaced_by}</code></a></p>}
      </li>)}
    </ol>}
  </section>
}
