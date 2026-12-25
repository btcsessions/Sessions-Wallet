// Asks a remote Nostr signer (Amber, over NIP-46) to sign events, checks each signature, and
// optionally publishes them. The signing key never comes here: every signature is a request the
// owner approves on his phone.
//
//   node nostr-sign.mjs <templates.json> <out dir>
//
// templates.json: [{ "name": "file-name", "kind": 1063, "content": "...", "tags": [["x","..."]] }]
// Environment:
//   BUNKER          the bunker:// address of the signer connection (secret; never printed)
//   CLIENT          64 hex characters: this workflow's own identity towards the signer (secret)
//   WAIT            seconds to wait for each answer from the phone (default 600)
//   PUBLISH_RELAYS  space-separated relays to publish the signed events to (empty: publish nothing)
//   WANT_NPUB       if set, the signatures must come from this npub
import { readFileSync, writeFileSync, mkdirSync } from 'node:fs'
import { SimplePool } from 'nostr-tools/pool'
import { BunkerSigner, parseBunkerInput } from 'nostr-tools/nip46'
import { verifyEvent, getPublicKey } from 'nostr-tools/pure'
import { npubEncode, neventEncode } from 'nostr-tools/nip19'

const [templatesPath, outDir] = process.argv.slice(2)
const { BUNKER = '', CLIENT = '', WANT_NPUB = '' } = process.env
const WAIT = Number(process.env.WAIT || 600) * 1000
const publishRelays = (process.env.PUBLISH_RELAYS || '').split(/\s+/).filter(Boolean)

const log = (...a) => console.log(...a)
const fail = (msg) => { console.log(`::error::${msg}`); process.exit(1) }
const host = (url) => url.replace(/^wss?:\/\//, '').replace(/\/.*$/, '')
const within = (ms, what, p) => Promise.race([
  p,
  new Promise((_, no) => setTimeout(() => no(new Error(`no answer within ${Math.round(ms / 1000)} s: ${what}`)), ms)),
])

const sleep = (ms) => new Promise((r) => setTimeout(r, ms))
// Signer messages are not stored by relays: one sent while the phone is reconnecting is simply lost.
// So a request that gets no answer is asked again every `every` ms until `total` has passed.
// An answer to any of the attempts counts; a refusal from the signer ends it at once.
async function ask(what, make, every, total) {
  const started = Date.now(); const attempts = []
  while (Date.now() - started < total) {
    const p = make(); p.catch(() => {}); attempts.push(p)
    const left = total - (Date.now() - started)
    const r = await Promise.race([
      Promise.any(attempts).then((v) => ({ v }), (e) => ({ e })),
      sleep(Math.min(every, left)).then(() => null),
    ])
    if (r && 'v' in r) return r.v
    if (r && r.e) throw (r.e.errors?.[0] ?? r.e)
    if (Date.now() - started < total) log(`  no answer yet for ${what}; asking again`)
  }
  throw new Error(`no answer within ${Math.round(total / 1000)} s: ${what}`)
}

if (!templatesPath || !outDir) fail('usage: nostr-sign.mjs <templates.json> <out dir>')
if (!/^[0-9a-f]{64}$/.test(CLIENT)) fail('NOSTR_CLIENT_KEY must be exactly 64 hex characters (0-9, a-f), with no spaces or line break')
const bp = await parseBunkerInput(BUNKER.trim())
if (!bp || !bp.pubkey) fail('NOSTR_BUNKER_URL is not a bunker:// address')
if (!bp.relays.length) fail('The bunker address names no relay')

const clientKey = Uint8Array.from(CLIENT.match(/../g).map((h) => parseInt(h, 16)))
log(`Connection key in the bunker address: ${npubEncode(bp.pubkey)}`)
log(`This workflow's own key (what the signer sees asking): ${npubEncode(getPublicKey(clientKey))}`)
log(`The address carries a secret: ${bp.secret ? 'yes' : 'no'}`)

// Which of the connection's relays answer from here? A dead one is left out, so it can't hold things up.
const reachable = async (url) => new Promise((done) => {
  let ws
  const t = setTimeout(() => { try { ws?.close() } catch {} ; done(false) }, 8000)
  try {
    ws = new WebSocket(url)
    ws.onopen = () => { clearTimeout(t); ws.close(); done(true) }
    ws.onerror = () => { clearTimeout(t); done(false) }
  } catch { clearTimeout(t); done(false) }
})
const relays = []
for (const r of bp.relays) {
  const ok = await reachable(r)
  log(`Relay ${host(r)}: ${ok ? 'reachable' : 'NOT reachable, left out'}`)
  if (ok) relays.push(r)
}
if (!relays.length) fail('None of the connection\'s relays can be reached from here')

const pool = new SimplePool()
const signer = BunkerSigner.fromBunker(clientKey, { ...bp, relays }, {
  pool,
  onauth: (url) => log(`The signer asks for a web page to be opened to approve this (not expected with Amber): ${host(url)}`),
})

log('Asking the signer to accept this connection. Look at the phone now.')
try {
  await within(WAIT, 'connect', signer.connect({ name: 'Sessions Wallet releases' }))
  log('The signer accepted the connection.')
} catch (e) {
  // A signer that already knows this app may refuse a second "connect"; the next call shows whether it works.
  log(`Connect was not acknowledged (${String(e?.message || e).slice(0, 200)}). Trying a request anyway.`)
}

let signerPub
try {
  await sleep(3000)
  signerPub = await ask('which key signs', () => signer.getPublicKey(), 15000, WAIT)
} catch (e) {
  fail(`The signer did not answer: ${String(e?.message || e).slice(0, 200)}`)
}
const npub = npubEncode(signerPub)
log(`Signing key: ${npub}`)
if (WANT_NPUB && WANT_NPUB !== npub) fail(`The signer signs as ${npub}, expected ${WANT_NPUB}`)

mkdirSync(outDir, { recursive: true })
const templates = JSON.parse(readFileSync(templatesPath, 'utf8'))
const lines = []
for (const t of templates) {
  log(`Asking for a signature: ${t.name}. Approve it on the phone.`)
  let ev
  try {
    // The same event each time it is asked, so a second prompt on the phone is the same request, not a new one.
    const template = { kind: t.kind, content: t.content, tags: t.tags, created_at: Math.floor(Date.now() / 1000) }
    ev = await ask(`signature for ${t.name}`, () => signer.signEvent(template), 45000, WAIT)
  } catch (e) {
    fail(`No signature for ${t.name}: ${String(e?.message || e).slice(0, 200)}`)
  }
  // Checked here, independently of the signer: right key, right content, valid signature.
  const copy = { ...ev }
  if (!verifyEvent(copy)) fail(`The signature for ${t.name} does not verify`)
  if (ev.pubkey !== signerPub) fail(`${t.name} was signed by a different key`)
  if (ev.kind !== t.kind || ev.content !== t.content || JSON.stringify(ev.tags) !== JSON.stringify(t.tags)) {
    fail(`${t.name}: the signer signed something other than what was asked`)
  }
  writeFileSync(`${outDir}/${t.name}.json`, JSON.stringify(ev, null, 2) + '\n')
  log(`Signed and verified: ${t.name} (event ${ev.id})`)

  if (publishRelays.length) {
    const results = await Promise.allSettled(pool.publish(publishRelays, ev).map((p) => within(15000, 'publish', p)))
    let ok = 0
    results.forEach((r, i) => {
      if (r.status === 'fulfilled') ok++
      log(`  ${host(publishRelays[i])}: ${r.status === 'fulfilled' ? 'published' : 'refused (' + String(r.reason?.message || r.reason).slice(0, 120) + ')'}`)
    })
    if (!ok) fail(`${t.name} was signed but no relay took it`)
    lines.push(`- \`${t.name}\`: event \`${neventEncode({ id: ev.id, relays: publishRelays.slice(0, 2), author: ev.pubkey })}\``)
  }
}
writeFileSync(`${outDir}/npub`, npub + '\n')
writeFileSync(`${outDir}/events.md`, lines.join('\n') + (lines.length ? '\n' : ''))
try { await within(3000, 'close', signer.close()) } catch {}
process.exit(0)
