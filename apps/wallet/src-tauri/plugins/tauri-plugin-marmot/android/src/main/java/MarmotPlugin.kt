package io.btcsessions.marmot

import android.app.Activity
import android.util.Log
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSArray
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import dev.ipf.marmotkit.AppMessageRecordFfi
import dev.ipf.marmotkit.CreateGroupOptionsFfi
import dev.ipf.marmotkit.Marmot
import dev.ipf.marmotkit.MarmotAndroid
import dev.ipf.marmotkit.MarmotKitException
import dev.ipf.marmotkit.MarmotOptions
import dev.ipf.marmotkit.SecretStore
import dev.ipf.marmotkit.marmotDeploymentNeutral
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

private const val TAG = "SessionsMarmot"

/**
 * The account key, in memory only. The wallet hands it over on start (it's
 * derived from the seed, which the wallet keeps); nothing is written to the
 * phone's keystore, so a locked or wiped wallet leaves no key behind.
 */
private class MemorySecrets : SecretStore {
    private val byAccount = ConcurrentHashMap<String, String>()
    private val labels = ConcurrentHashMap<String, String>()

    fun put(accountHex: String, secretHex: String) {
        byAccount[accountHex] = secretHex
    }

    fun clear() {
        byAccount.clear()
        labels.clear()
    }

    override fun hasSecretForLabel(label: String): Boolean =
        labels[label]?.let { byAccount.containsKey(it) } ?: false

    override fun hasSecretForAccountId(accountIdHex: String): Boolean = byAccount.containsKey(accountIdHex)

    override fun writeSecret(label: String, accountIdHex: String, secretKeyHex: String) {
        labels[label] = accountIdHex
        byAccount[accountIdHex] = secretKeyHex
    }

    override fun loadSecret(label: String, accountIdHex: String): String {
        val id = accountIdHex.ifEmpty { labels[label] ?: "" }
        return byAccount[id] ?: throw MarmotKitException.SecretNotFound("no key for this account")
    }

    override fun removeSecret(label: String, accountIdHex: String) {
        // The wallet owns the key: Marmot forgetting an account doesn't erase it.
        labels.remove(label)
    }
}

@InvokeArg
class StartArgs {
    var root: String = ""
    var relays: Array<String> = arrayOf()
    var secretHex: String = ""
    var pubkeyHex: String = ""
}

@InvokeArg
class NameArgs {
    var name: String = ""
}

@InvokeArg
class GroupArgs {
    var groupId: String = ""
}

@InvokeArg
class MembersArgs {
    var groupId: String = ""
    var members: Array<String> = arrayOf()
}

@InvokeArg
class SendArgs {
    var groupId: String = ""
    var kind: Long = 0
    var content: String = ""
}

@InvokeArg
class TextArgs {
    var groupId: String = ""
    var text: String = ""
}

@InvokeArg
class MessagesArgs {
    var groupId: String = ""
    var kinds: Array<Long> = arrayOf()
    var limit: Long = 500
}

/** Group vault messaging: MarmotKit (MLS over Nostr) in its own native library. */
@TauriPlugin
class MarmotPlugin(private val activity: Activity) : Plugin(activity) {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val lock = Mutex()
    private val secrets = MemorySecrets()
    private var marmot: Marmot? = null
    private var account: String? = null
    private var root: String? = null

    companion object {
        @Volatile private var initialized = false
    }

    /** Never blank: a blank message reaches the screen as nothing at all. */
    private fun message(e: Throwable): String {
        // Several of the library's errors carry nothing but an account's key,
        // so their text alone ("account=…") doesn't say which one it was:
        // name those. (Until 0.1.103 two different failures read the same.)
        if (e is MarmotKitException.DirectoryLookupIncomplete) return "the relays didn't answer in time. Check the connection and try again"
        if (e is MarmotKitException.DuplicateIdentity) return "the identity already exists"
        val said = when (e) {
            is MarmotKitException -> {
                val text = (e.message ?: "").removePrefix("details=").removePrefix("message=")
                if (text.startsWith("account=")) "${e.javaClass.simpleName}: $text" else text
            }
            else -> e.message ?: ""
        }.trim()
        if (said.isNotEmpty()) return said
        val cause = e.cause?.message?.trim().orEmpty()
        return if (cause.isNotEmpty()) "${e.javaClass.simpleName}: $cause" else e.javaClass.simpleName
    }

    /** Say which part of starting up failed. */
    private inline fun <T> step(what: String, block: () -> T): T =
        try {
            block()
        } catch (e: kotlin.coroutines.cancellation.CancellationException) {
            throw e
        } catch (e: Throwable) {
            throw IllegalStateException("$what: ${message(e)}", e)
        }

    /** Run `block` off the main thread and answer the invoke. */
    private fun run(invoke: Invoke, what: String, block: suspend () -> JSObject) {
        scope.launch {
            try {
                invoke.resolve(block())
            } catch (e: Throwable) {
                Log.w(TAG, "$what failed", e)
                invoke.reject(message(e))
            }
        }
    }

    private fun ready(): Pair<Marmot, String> {
        val m = marmot ?: throw IllegalStateException("Group messaging isn't started")
        val a = account ?: throw IllegalStateException("Group messaging isn't signed in")
        return m to a
    }

    private fun nsec(secretHex: String): String = Bech32.encode("nsec", hexToBytes(secretHex))

    @Command
    fun start(invoke: Invoke) {
        val args = invoke.parseArgs(StartArgs::class.java)
        run(invoke, "start") {
            lock.withLock {
                val current = marmot
                if (current != null && account == args.pubkeyHex && root == args.root) {
                    return@withLock JSObject().put("account", args.pubkeyHex).put("running", true)
                }
                if (current != null) {
                    try { current.shutdownAndClose() } catch (e: Throwable) { Log.w(TAG, "close", e) }
                    marmot = null
                    account = null
                }
                if (!initialized) {
                    step("loading") { MarmotAndroid.initialize(activity.applicationContext) }
                    initialized = true
                }
                secrets.put(args.pubkeyHex, args.secretHex)
                val relays = args.relays.toList()
                val options = MarmotOptions(
                    relayPolicy = null,
                    cursorPersistence = null,
                    clientName = "Sessions Wallet",
                    secretStore = secrets,
                    attachmentAcquisitionMode = null,
                    moderationReportConfig = null,
                    deployment = marmotDeploymentNeutral(),
                )
                val m = step("opening") { Marmot.newWithConfiguration(args.root, relays, options) }
                // Why sign-in went the way it did, for the support details.
                var note: String? = null
                try {
                    step("connecting") { m.start() }
                    val mine = step("reading accounts") { m.listAccounts() }.firstOrNull { it.accountIdHex == args.pubkeyHex }
                    if (mine == null) {
                        // A new identity. The relays are asked about it first,
                        // and a slow answer is worth a second and third try
                        // before the person is told.
                        var tries = 0
                        while (true) {
                            try {
                                step("signing in") { m.login(nsec(args.secretHex), relays, relays, relays) }
                                break
                            } catch (e: IllegalStateException) {
                                val why = e.cause
                                if (why is MarmotKitException.DuplicateIdentity) {
                                    try { m.signInAccount(args.pubkeyHex) } catch (again: Throwable) { note = message(again) }
                                    break
                                }
                                if (why !is MarmotKitException.DirectoryLookupIncomplete || ++tries >= 3) throw e
                                kotlinx.coroutines.delay(2000)
                            }
                        }
                    } else if (!mine.running) {
                        // An identity this phone already has is never a reason
                        // to stop (0.1.101 let a failed `login` here block a
                        // phone that had been working). Sign it back in as
                        // before; if it still isn't running, `login` may carry
                        // on a set-up that was cut short. Whatever either one
                        // says is kept for the support details, nothing more.
                        try { m.signInAccount(args.pubkeyHex) } catch (e: Throwable) { note = message(e) }
                        val now = try { m.listAccounts().firstOrNull { it.accountIdHex == args.pubkeyHex } } catch (e: Throwable) { null }
                        if (now?.running != true) {
                            try {
                                m.login(nsec(args.secretHex), relays, relays, relays)
                            } catch (e: Throwable) {
                                note = listOfNotNull(note, "login: ${message(e)}").joinToString("; ")
                            }
                        }
                        note?.let { Log.i(TAG, "sign in: $it") }
                    }
                } catch (e: Throwable) {
                    // Never leave a half-started runtime behind: the next try
                    // would open a second one over the same folder.
                    try { m.shutdownAndClose() } catch (c: Throwable) { Log.w(TAG, "close", c) }
                    throw e
                }
                val after = try { m.listAccounts().firstOrNull { it.accountIdHex == args.pubkeyHex } } catch (e: Throwable) { null }
                marmot = m
                account = args.pubkeyHex
                root = args.root
                val out = JSObject().put("account", args.pubkeyHex).put("running", true)
                if (after != null) {
                    out.put("worker", after.running)
                    out.put("signedOut", after.signedOut)
                }
                note?.let { out.put("note", it) }
                out
            }
        }
    }

    @Command
    fun stop(invoke: Invoke) {
        run(invoke, "stop") {
            lock.withLock {
                marmot?.let { try { it.shutdownAndClose() } catch (e: Throwable) { Log.w(TAG, "close", e) } }
                marmot = null
                account = null
                secrets.clear()
            }
            JSObject()
        }
    }

    @Command
    fun createGroup(invoke: Invoke) {
        val args = invoke.parseArgs(NameArgs::class.java)
        run(invoke, "createGroup") {
            val (m, a) = ready()
            val id = m.createGroupWithOptions(a, args.name, listOf(), CreateGroupOptionsFfi(description = null, initialImage = null, disappearingMessageSecs = 0uL))
            JSObject().put("groupId", id)
        }
    }

    @Command
    fun invite(invoke: Invoke) {
        val args = invoke.parseArgs(MembersArgs::class.java)
        run(invoke, "invite") {
            val (m, a) = ready()
            m.inviteMembers(a, args.groupId, args.members.toList())
            JSObject()
        }
    }

    @Command
    fun remove(invoke: Invoke) {
        val args = invoke.parseArgs(MembersArgs::class.java)
        run(invoke, "remove") {
            val (m, a) = ready()
            m.removeMembers(a, args.groupId, args.members.toList())
            JSObject()
        }
    }

    @Command
    fun accept(invoke: Invoke) {
        val args = invoke.parseArgs(GroupArgs::class.java)
        run(invoke, "accept") {
            val (m, a) = ready()
            m.acceptGroupInvite(a, args.groupId)
            JSObject()
        }
    }

    @Command
    fun decline(invoke: Invoke) {
        val args = invoke.parseArgs(GroupArgs::class.java)
        run(invoke, "decline") {
            val (m, a) = ready()
            m.declineGroupInvite(a, args.groupId)
            JSObject()
        }
    }

    @Command
    fun leave(invoke: Invoke) {
        val args = invoke.parseArgs(GroupArgs::class.java)
        run(invoke, "leave") {
            val (m, a) = ready()
            // Leaving fails when we're the only member or admin; wiping it
            // here is what matters.
            try { m.leaveGroup(a, args.groupId) } catch (e: Throwable) { Log.w(TAG, "leave", e) }
            m.deleteGroupLocal(a, args.groupId)
            JSObject()
        }
    }

    @Command
    fun groups(invoke: Invoke) {
        run(invoke, "groups") {
            val (m, a) = ready()
            val items = JSArray()
            for (row in m.chatList(a, true)) {
                val o = JSObject()
                    .put("groupId", row.groupIdHex)
                    .put("name", row.groupName.ifEmpty { row.title })
                    .put("pending", row.pendingConfirmation)
                    .put("unread", row.unreadCount.toLong())
                if (row.pendingConfirmation) {
                    try {
                        val d = m.groupDetails(a, row.groupIdHex)
                        d.group.welcomerAccountIdHex?.let { o.put("welcomer", it) }
                    } catch (e: Throwable) {
                        Log.i(TAG, "details: ${e.message}")
                    }
                }
                items.put(o)
            }
            JSObject().put("items", items)
        }
    }

    @Command
    fun members(invoke: Invoke) {
        val args = invoke.parseArgs(GroupArgs::class.java)
        run(invoke, "members") {
            val (m, a) = ready()
            val members = JSArray()
            for (x in m.groupMembers(a, args.groupId)) members.put(x.memberIdHex)
            val admins = JSArray()
            try {
                for (x in m.groupDetails(a, args.groupId).group.admins) admins.put(x)
            } catch (e: Throwable) {
                Log.i(TAG, "admins: ${e.message}")
            }
            JSObject().put("members", members).put("admins", admins)
        }
    }

    /** For the support details: how many relays are really connected right now. Counts only. */
    @Command
    fun relayHealth(invoke: Invoke) {
        run(invoke, "relayHealth") {
            val (m, _) = ready()
            val h = m.relayHealth()
            JSObject()
                .put("total", h.totalRelays.toInt())
                .put("connected", h.connected.toInt())
                .put("connecting", h.connecting.toInt())
                .put("disconnected", h.disconnected.toInt())
                .put("attempts", h.connectionAttempts.toInt())
                .put("successes", h.connectionSuccesses.toInt())
                .put("forwarderRunning", h.notificationForwarderRunning)
        }
    }

    /** For the support details: whether this group has fallen out of step on this device. Flags and counts only. */
    @Command
    fun recovery(invoke: Invoke) {
        val args = invoke.parseArgs(GroupArgs::class.java)
        run(invoke, "recovery") {
            val (m, a) = ready()
            val r = m.groupRecoveryStatus(a, args.groupId)
            JSObject()
                .put("automaticRecoveryFailed", r.automaticRecoveryFailed)
                .put("historyMayBeIncomplete", r.historyMayBeIncomplete)
                .put("rejoinInvitations", r.rejoinInvitations.size)
                .put("pendingReinvites", r.pendingReinvites.toInt())
                .put("failedReinvites", r.failedReinvites.toInt())
        }
    }

    /** For the support details: the group's key version, member count, and whether a change by this device is still owed to a relay. Numbers and flags only. */
    @Command
    fun groupState(invoke: Invoke) {
        val args = invoke.parseArgs(GroupArgs::class.java)
        run(invoke, "groupState") {
            val (m, a) = ready()
            val d = m.groupDetails(a, args.groupId)
            val o = JSObject()
                .put("epoch", d.mlsState.epoch.toLong())
                .put("memberCount", d.mlsState.memberCount.toInt())
                .put("groupRelays", d.group.relays.size)
                .put("pendingConfirmation", d.group.pendingConfirmation)
                .put("unrecoverable", d.group.unrecoverable || d.mlsState.unrecoverable)
            val owed = m.groupCommitDelivery(a, args.groupId)
            if (owed != null) {
                o.put("changeOwed", true)
                    .put("owedRelays", owed.owedRelayUrls.size)
                    .put("owedOf", owed.relayCount.toInt())
                    .put("owedSince", owed.since.toLong())
            }
            o
        }
    }

    @Command
    fun send(invoke: Invoke) {
        val args = invoke.parseArgs(SendArgs::class.java)
        run(invoke, "send") {
            val (m, a) = ready()
            m.sendCustomEvent(a, args.groupId, args.kind.toULong(), listOf(), args.content)
            JSObject()
        }
    }

    @Command
    fun sendText(invoke: Invoke) {
        val args = invoke.parseArgs(TextArgs::class.java)
        run(invoke, "sendText") {
            val (m, a) = ready()
            m.sendText(a, args.groupId, args.text)
            JSObject()
        }
    }

    private fun json(r: AppMessageRecordFfi): JSObject = JSObject()
        .put("id", r.messageIdHex)
        .put("sender", r.sender)
        .put("kind", r.kind.toLong())
        .put("content", r.plaintext)
        .put("createdAt", r.recordedAt.toLong())

    @Command
    fun messages(invoke: Invoke) {
        val args = invoke.parseArgs(MessagesArgs::class.java)
        run(invoke, "messages") {
            val (m, a) = ready()
            val kinds = if (args.kinds.isEmpty()) null else args.kinds.map { it.toULong() }
            val list = m.messages(a, args.groupId, args.limit.toUInt(), kinds)
            val items = JSArray()
            list.sortedBy { it.recordedAt }.forEach { items.put(json(it)) }
            JSObject().put("items", items)
        }
    }
}

private fun hexToBytes(hex: String): ByteArray {
    require(hex.length % 2 == 0) { "odd hex" }
    return ByteArray(hex.length / 2) { i -> hex.substring(i * 2, i * 2 + 2).toInt(16).toByte() }
}

/** BIP-173 bech32, enough for an nsec. */
private object Bech32 {
    private const val CHARSET = "qpzry9x8gf2tvdw0s3jn54khce6mua7l"
    private val GEN = intArrayOf(0x3b6a57b2, 0x26508e6d, 0x1ea119fa, 0x3d4233dd, 0x2a1462b3)

    private fun polymod(values: IntArray): Int {
        var chk = 1
        for (v in values) {
            val b = chk ushr 25
            chk = ((chk and 0x1ffffff) shl 5) xor v
            for (i in 0 until 5) if (((b ushr i) and 1) == 1) chk = chk xor GEN[i]
        }
        return chk
    }

    private fun hrpExpand(hrp: String): IntArray =
        IntArray(hrp.length * 2 + 1) { i ->
            when {
                i < hrp.length -> hrp[i].code ushr 5
                i == hrp.length -> 0
                else -> hrp[i - hrp.length - 1].code and 31
            }
        }

    private fun toWords(data: ByteArray): IntArray {
        val out = ArrayList<Int>()
        var acc = 0
        var bits = 0
        for (b in data) {
            acc = (acc shl 8) or (b.toInt() and 0xff)
            bits += 8
            while (bits >= 5) {
                bits -= 5
                out.add((acc ushr bits) and 31)
            }
        }
        if (bits > 0) out.add((acc shl (5 - bits)) and 31)
        return out.toIntArray()
    }

    fun encode(hrp: String, data: ByteArray): String {
        val words = toWords(data)
        val values = hrpExpand(hrp) + words + IntArray(6)
        val mod = polymod(values) xor 1
        val checksum = IntArray(6) { i -> (mod ushr (5 * (5 - i))) and 31 }
        return hrp + "1" + (words + checksum).joinToString("") { CHARSET[it].toString() }
    }
}
