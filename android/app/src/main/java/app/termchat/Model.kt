package app.termchat

import org.unifiedpush.android.connector.INSTANCE_DEFAULT
import org.unifiedpush.android.connector.UnifiedPush
import android.app.ActivityManager
import android.content.Context
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.provider.DocumentsContract
import android.util.Base64
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import app.termchat.engine.Account
import app.termchat.engine.Event
import app.termchat.engine.Listener
import app.termchat.engine.MessageKey
import app.termchat.engine.backupId
import app.termchat.engine.imagePixelLimit
import java.io.File
import kotlin.concurrent.thread

/** Minutes without a touch before the app locks itself; no "never" (ADR-021). */
val LOCK_CHOICES = listOf(1, 5, 15, 30)

/** What another app shared: text, or one file read into memory (at most 25 MiB). */
class Share(val text: String?, val name: String?, val bytes: ByteArray?)

/** ADR-071: a resolved jump target. `row` is a validated hint; the key is stable. */
data class JumpTarget(val key: MessageKey, val row: UInt? = null)

sealed interface Screen {
    data object Start : Screen
    data object Chats : Screen
    data object Search : Screen
    data class Chat(val index: UInt, val ask: String? = null, val target: JumpTarget? = null) : Screen
    data class Group(val index: UInt, val target: JumpTarget? = null) : Screen
    data object Invite : Screen
    data object Add : Screen
    data class Settings(val tab: Int = 0) : Screen
    data object News : Screen
    data object Bridges : Screen
    /** ADR-028: our devices, on the main one. */
    data object Devices : Screen
    /** ADR-028: this new device's link code. */
    data object LinkCode : Screen
    /** A group thread (W2): its root and the flat answers to it. */
    data class Thread(val index: UInt, val root: app.termchat.engine.MessageKey, val target: JumpTarget? = null) : Screen
}

/** Everything on screen; the engine reports through [Listener] on its own thread. */
class Model(private val context: Context) : Listener {
    val dir: String = context.filesDir.absolutePath
    val stateWrapper = StateKeyStore(context.applicationContext)
    private val main = Handler(Looper.getMainLooper())

    var account by mutableStateOf<Account?>(null)
        private set
    var screen by mutableStateOf<Screen>(Screen.Start)
    /** Bumped on every change, so screens re-read the account. */
    var version by mutableIntStateOf(0)
        private set
    var note by mutableStateOf("")
    /** Text or a file shared from another app, waiting for the user to pick a chat. */
    var share by mutableStateOf<Share?>(null)
    /** The latest share asked for; an older import that ends later is dropped (audit G7, 2026-11-30d). */
    var shareSeq = 0
    /** The chat or group whose local icon is being chosen. */
    var picking by mutableStateOf<app.termchat.engine.Place?>(null)
    val foldedGroups = androidx.compose.runtime.mutableStateMapOf<String, Boolean>()
    /** ADR-074: the channel open in each group by group id, kept while a thread is open; in memory only. */
    val groupChannel = androidx.compose.runtime.mutableStateMapOf<String, String>()
    var notice by mutableStateOf<String?>(null)
    var aiForm by mutableStateOf(false)
    var wipeAnyway by mutableStateOf<String?>(null)
    /** What was typed in a thread's composer, and which thread it belongs to. */
    var threadDraft by mutableStateOf("")
    var threadDraftKey by mutableStateOf("")
    var leaving by mutableStateOf(false)
    /** Shown on the first-run screen after a wipe. */
    var wipedNote by mutableStateOf("")
    /** Counts wipes, so the first-run screen looks at the disk again. */
    var wipes by mutableIntStateOf(0)
        private set
    var busy by mutableStateOf(false)
    var lastInput = System.currentTimeMillis()
    /** The app is on screen (between onStart and onStop). */
    var visible = false

    /** ADR-044 amendment 1: this phone's pixel limit for the image viewer. */
    val imagePixels: ULong by lazy {
        val activity = context.getSystemService(ActivityManager::class.java)
        val memory = ActivityManager.MemoryInfo()
        activity.getMemoryInfo(memory)
        imagePixelLimit(activity.isLowRamDevice, memory.totalMem.toULong())
    }

    // Plain settings, like the terminal's settings.json (ADR-008); wiped with the state.
    private val prefs = context.getSharedPreferences("settings", Context.MODE_PRIVATE)
    var showFormatting by mutableStateOf(prefs.getBoolean("show_formatting", true))
        private set

    fun toggleFormatting() {
        showFormatting = !showFormatting
        prefs.edit().putBoolean("show_formatting", showFormatting).apply()
    }

    var notify by mutableStateOf(prefs.getBoolean("notify", false))
        private set
    /** Keep the relay connection while the app is in the background (ADR-012). */
    var stay by mutableStateOf(prefs.getBoolean("stay", false))
        private set
    /** ADR-041: delivery receipts on, read receipts off and mutual, by default. */
    var receipts by mutableStateOf(prefs.getBoolean("receipts", true))
        private set
    var readReceipts by mutableStateOf(prefs.getBoolean("read_receipts", false))
        private set

    /** ADR-068: set a status and see the contacts'; off by default. */
    var statusEnabled by mutableStateOf(prefs.getBoolean("status", false))
        private set

    /** Rule 18: AI contacts leave no trace until this is on or one exists. */
    var aiContactsOn by mutableStateOf(prefs.getBoolean("ai_contacts", false))
        private set

    fun aiContactsOn(on: Boolean) {
        aiContactsOn = on
        prefs.edit().putBoolean("ai_contacts", on).apply()
        changed()
    }

    /** AI menus and buttons: the setting is on, or an AI contact already exists. */
    fun aiShown() = aiContactsOn || account?.aiContacts()?.isNotEmpty() == true

    fun statusOn(on: Boolean) {
        statusEnabled = on
        prefs.edit().putBoolean("status", on).apply()
        account?.setStatusEnabled(on)
        changed()
    }

    fun receiptsOn(delivered: Boolean, read: Boolean) {
        receipts = delivered
        readReceipts = read
        prefs.edit().putBoolean("receipts", delivered).putBoolean("read_receipts", read).apply()
        account?.setReceipts(delivered, read)
    }

    /** Minutes before the idle lock (ADR-021); plain, so the lock screen has it. */
    var lockMinutes by mutableIntStateOf(prefs.getInt("lock", 5).coerceIn(1, 30))
        private set

    fun nextLock() {
        val at = LOCK_CHOICES.indexOf(lockMinutes)
        lockMinutes = LOCK_CHOICES[if (at < 0) 1 else (at + 1) % LOCK_CHOICES.size]
        prefs.edit().putInt("lock", lockMinutes).apply()
    }

    /** ADR-079: holding the chat list title for 3 seconds wipes like MOVED. */
    var panic by mutableStateOf(prefs.getBoolean("panic", false))
        private set

    fun panicOn(on: Boolean) { panic = on; prefs.edit().putBoolean("panic", on).apply() }

    /** ADR-079: the launcher icon; read from the system, so a wipe keeps it. */
    var disguise by mutableStateOf(Disguise.current(context))
        private set

    fun useDisguise(choice: Disguise) {
        if (choice == disguise) return
        disguise = choice
        Disguise.use(context, choice)
    }

    /** The UnifiedPush endpoint the relay should wake (ADR-012); kept for the next unlock. */
    var push by mutableStateOf(prefs.getString("push", null))
        private set
    /** An incognito invite that became ready (ADR-023); the invite panel takes it. */
    var readyInvite by mutableStateOf<String?>(null)
    /** UnifiedPush instances registered in this process: every queue has one, and contacts add more. */
    private val registered = mutableSetOf<String>()

    /** `instance` is one queue's: "default" is the main invite queue, else an
     *  incognito identity's or a contact's (ADR-014, ADR-023). */
    fun pushEndpoint(instance: String, url: String?) {
        if (instance == INSTANCE_DEFAULT) {
            push = url
            prefs.edit().putString("push", url).apply()
        }
        account?.setPush(instance, url)
    }

    /** Wake-ups off for every identity. */
    fun stopPush() {
        for (instance in account?.pushInstances() ?: listOf(INSTANCE_DEFAULT)) {
            UnifiedPush.unregister(context, instance)
            pushEndpoint(instance, null)
        }
        registered.clear()
    }

    /** With wake-ups on, every queue gets its own endpoint; a shared one would
     *  let the relay link them (ADR-023). New contacts bring new queues. */
    fun syncPush() {
        val a = account ?: return
        if (push == null) return
        for (instance in a.pushInstances()) if (registered.add(instance)) UnifiedPush.register(context, instance)
    }

    /** A wake-up from the push server: a message waits on the relay, which holds
     *  no connection of this identity. An unlocked account dials it again (ADR-012). */
    fun woken(instance: String) {
        account?.woken(instance)
        // Unlocked, the message itself alerts once it is read, and a muted chat
        // stays quiet; locked, nothing can tell which chat it is for.
        if (account == null) {
            context.getSystemService(android.app.NotificationManager::class.java)
                .notify(ID_MESSAGE, notification(context, CHANNEL_MESSAGES, "New message"))
        }
    }

    fun notifyOn(on: Boolean) { notify = on; prefs.edit().putBoolean("notify", on).apply() }

    fun stayOn(on: Boolean) {
        stay = on
        prefs.edit().putBoolean("stay", on).apply()
        link()
    }

    /** The service runs while an account is open and the user asked to stay connected. */
    private fun link() {
        if (account != null && stay) ConnectionService.start(context) else ConnectionService.stop(context)
    }

    // Runs as long as the process does, with or without a screen.
    private val idleCheck = object : Runnable {
        override fun run() { lockIfIdle(); main.postDelayed(this, 10_000) }
    }

    /** Plain, like the TUI's settings.json, so the lock screen has it before the password. */
    fun useTheme(name: String) {
        Tc.use(name)
        prefs.edit().putString("theme", name).apply()
    }

    fun useLook(name: String) {
        Tc.useLook(name)
        prefs.edit().putString("look", name).apply()
    }

    init {
        Tc.use(prefs.getString("theme", DEFAULT_THEME) ?: DEFAULT_THEME)
        prefs.getString("look", null)?.let { Tc.useLook(it) }
        channels(context)
        main.postDelayed(idleCheck, 10_000)
    }

    override fun onEvent(event: Event) = main.post {
        when (event) {
            is Event.Note -> note = event.text
            is Event.Notice -> notice = event.text
            is Event.WipeAnyway -> { leaving = false; wipeAnyway = event.why }
            is Event.Wiped -> wiped(event.note)
            is Event.Alert -> alert(event.index)
            is Event.GroupAlert -> alert(null, event.index, event.inView)
            is Event.Invite -> { readyInvite = event.text; syncPush() }
            is Event.Reminder -> reminded(event.at)
        }
    }.let {}

    override fun onChange() = main.post { version++; syncPush(); armReminder() }.let {}

    /** PLAN Q4: when the reminders come due, kept plain like the lock time, so a
     *  locked app can ring each in turn. Times only: never which chat or what. */
    private fun armReminder() {
        val a = account ?: return
        keepReminders(a.reminders().map { it.toLong() })
    }

    private fun keepReminders(at: List<Long>) {
        val list = at.joinToString(",")
        if (list != prefs.getString("reminders", "")) prefs.edit().putString("reminders", list).apply()
        ReminderAlarm.arm(context, at.firstOrNull()?.toULong())
    }

    /** The alarm went off. Unlocked, the engine rings what is due. Locked, nothing can
     *  tell which chat: "Reminder" for what is due, then the alarm for the next. */
    fun alarm() {
        account?.let { return it.due() }
        val saved = prefs.getString("reminders", "").orEmpty().split(',').mapNotNull { it.toULongOrNull() }
        val step = app.termchat.engine.lockedAlarm(saved, prefs.getLong("reminded_until", 0).toULong(), (System.currentTimeMillis() / 1000).toULong())
        // At the unlock the engine rings these again: they were said already.
        prefs.edit().putLong("reminded_until", step.rungUntil.toLong()).apply()
        if (step.ring) ring()
        keepReminders(step.later.map { it.toLong() })
    }

    /** A reminder due at [at] came due in the engine; one said while locked is not again. */
    fun reminded(at: ULong) {
        if (app.termchat.engine.reminderUnsaid(at, prefs.getLong("reminded_until", 0).toULong())) ring()
    }

    /** "Reminder", nothing else: the text waits in the chat, over the input. Muted or not. */
    private fun ring() {
        if (!notify) return
        context.getSystemService(android.app.NotificationManager::class.java)
            .notify(ID_REMINDER, notification(context, CHANNEL_MESSAGES, "Reminder"))
    }

    /** Runs [work] off the main thread (Argon2 takes about a second), then [done] on it. */
    fun <T> slow(work: () -> T, done: (Result<T>) -> Unit) {
        busy = true
        thread {
            val result = runCatching(work)
            main.post { busy = false; done(result) }
        }
    }

    fun opened(a: Account) {
        account = a
        a.setReceipts(receipts, readReceipts)
        a.setStatusEnabled(statusEnabled)
        if (a.push() != push) a.setPush(INSTANCE_DEFAULT, push)
        syncPush()
        lastInput = System.currentTimeMillis()
        screen = Screen.Chats
        link()
        seen()
    }

    /** "New message", nothing else, and only when the chat is not in front of the user. */
    private fun alert(index: UInt?, group: UInt? = null, inView: Boolean = true) {
        val open = (screen as? Screen.Chat)?.index
        val openGroup = (screen as? Screen.Group)?.index
        // ADR-074: another channel of the open group still alerts.
        val inFront = if (group != null) openGroup == group && inView else open != null && open == index
        if (!notify || (visible && inFront)) return
        context.getSystemService(android.app.NotificationManager::class.java)
            .notify(ID_MESSAGE, notification(context, CHANNEL_MESSAGES, "New message"))
    }

    /** Back in front of an unlocked app: the chats show what arrived, the alert has done its job. */
    fun seen() {
        if (account != null) context.getSystemService(android.app.NotificationManager::class.java).cancel(ID_MESSAGE)
    }

    /** A half-typed thread answer is message text: it goes with the keys. */
    private fun dropThreadDraft() {
        threadDraft = ""
        threadDraftKey = ""
    }

    /** Saves and drops every key and message from memory. */
    fun lock() {
        account?.destroy()
        account = null
        dropThreadDraft()
        screen = Screen.Start
        notice = null
        leaving = false
        link()
    }

    /** Into the background: without "stay connected", an alarm locks the frozen app when the time is up (ADR-022). */
    fun armLock() {
        if (account != null && !stay) LockAlarm.arm(context, lastInput + lockMinutes * 60_000L)
    }

    /** Input. A touch after the time is up locks first: it must not undo a lock that is due. */
    fun touch() {
        lockIfIdle()
        lastInput = System.currentTimeMillis()
    }

    /** After the user changed something: the engine only reports the relay's changes. */
    fun changed() { version++; armReminder() }

    /** [lockMinutes] without a touch lock it, on screen or in the background (ADR-011, ADR-021),
     *  unless it is in the background and the user asked to stay connected (ADR-012). */
    fun lockIfIdle() {
        if (account != null && (visible || !stay) && System.currentTimeMillis() - lastInput >= lockMinutes * 60_000L) lock()
    }

    /** The state file is gone: SAF backups we know of go too (ADR-003, ADR-011). */
    fun wiped(note: String) {
        // The engine already asks for this through FFI; repeat it here because
        // cryptographic erasure must not depend on one callback path (ADR-070).
        stateWrapper.delete()
        eraseBackups()
        account?.destroy()
        account = null
        dropThreadDraft()
        // A pending share or one still importing must not outlive the account
        // (audit 2026-12-07, finding 8).
        share = null
        shareSeq++
        leaving = false
        wipeAnyway = null
        wipedNote = note
        wipes++
        screen = Screen.Start
        context.cacheDir.deleteRecursively()
        // Gone, not emptied: an empty settings file still says termchat was used.
        prefs.edit().clear().commit()
        context.deleteSharedPreferences("settings")
        Tc.use(DEFAULT_THEME)
        showFormatting = true
        notify = false
        stay = false
        lockMinutes = 5
        panic = false
        // Audit 2026-12-14 #3: nothing of the old account may stay on screen
        // or in memory: a duress unlock must look like a fresh install.
        receipts = true
        readReceipts = false
        statusEnabled = false
        aiContactsOn = false
        aiForm = false
        picking = null
        readyInvite = null
        foldedGroups.clear()
        groupChannel.clear()
        registered.clear()
        context.getSystemService(android.app.NotificationManager::class.java).run {
            cancel(ID_MESSAGE)
            cancel(ID_REMINDER)
        }
        LockAlarm.disarm(context)
        ReminderAlarm.arm(context, null)
        // Incognito instances stay with the distributor; the relay already forgot their keys.
        if (push != null) UnifiedPush.unregister(context)
        push = null
        link()
    }

    // Backups written or restored through the Storage Access Framework. The
    // engine erases files by path; a content URI can only be deleted, and only
    // from here. Kept beside the state, plain, like the engine's own list.
    private val safList get() = File(dir, "backups-saf")

    /** `id uri` per line: [id] is the backup's own (`backupId`), so a wipe
     *  erases only that copy, never what replaced it at the same URI. */
    fun rememberBackup(uri: Uri, id: ByteArray?) {
        val line = id?.let { b64(it) + " " + uri } ?: uri.toString()
        val known = safList.takeIf { it.exists() }?.readLines().orEmpty()
        if (line !in known) safList.appendText(line + "\n")
    }

    private fun b64(b: ByteArray) = Base64.encodeToString(b, Base64.NO_WRAP)

    /** The id of the document at [uri], from its first bytes: the header is enough. */
    fun idAt(uri: Uri): ByteArray? = runCatching {
        context.contentResolver.openInputStream(uri)?.use { s ->
            val head = ByteArray(4096)
            var n = 0
            while (n < head.size) {
                val r = s.read(head, n, head.size - n)
                if (r < 0) break
                n += r
            }
            backupId(head.copyOf(n))
        }
    }.getOrNull()

    fun eraseBackup(uri: Uri) {
        runCatching { DocumentsContract.deleteDocument(context.contentResolver, uri) }
    }

    private fun eraseBackups() {
        val list = safList.takeIf { it.exists() } ?: return
        for (line in list.readLines()) {
            val parts = line.split(' ', limit = 2)
            val uri = Uri.parse(parts.last())
            // Only the copy we wrote (Codex review 2026-12-05, 1). A line from
            // before 0.56 has no id and goes as it did then.
            val ours = parts.size == 1 || idAt(uri)?.let { b64(it) } == parts[0]
            if (ours) runCatching { DocumentsContract.deleteDocument(context.contentResolver, uri) }
        }
        // Overwritten first, like the engine's own files.
        list.writeBytes(ByteArray(list.length().toInt()))
        list.delete()
    }
}
