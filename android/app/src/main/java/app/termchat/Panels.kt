package app.termchat

import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.os.PersistableBundle
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.border
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import kotlinx.coroutines.delay
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.FilterQuality
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import app.termchat.engine.AiPreset
import app.termchat.engine.backupId
import app.termchat.engine.changelog
import app.termchat.engine.Place
import com.google.zxing.BarcodeFormat
import com.google.zxing.qrcode.QRCodeWriter
import com.journeyapps.barcodescanner.ScanContract
import com.journeyapps.barcodescanner.ScanOptions
import org.unifiedpush.android.connector.UnifiedPush
import java.io.File

@Composable
private fun Panel(m: Model, title: String, content: @Composable ColumnScope.() -> Unit) {
    Column(Modifier.fillMaxSize()) {
        Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 16.dp), verticalAlignment = Alignment.CenterVertically) {
            IconTap("back", "Back to chats") { m.screen = Screen.Chats }
            Text(title, style = Tc.name)
        }
        Line()
        Column(
            Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
            content = content,
        )
    }
}

/** The clipboard, marked sensitive so Android does not preview it. */
fun copy(context: Context, text: String) {
    val clip = ClipData.newPlainText("termchat", text)
    clip.description.extras = PersistableBundle().apply { putBoolean(ClipDescription.EXTRA_IS_SENSITIVE, true) }
    context.getSystemService(ClipboardManager::class.java).setPrimaryClip(clip)
}

internal fun qr(text: String): Bitmap {
    val bits = QRCodeWriter().encode(text, BarcodeFormat.QR_CODE, 0, 0)
    val bmp = Bitmap.createBitmap(bits.width, bits.height, Bitmap.Config.ARGB_8888)
    for (x in 0 until bits.width) for (y in 0 until bits.height) {
        bmp.setPixel(x, y, if (bits[x, y]) 0xFF000000.toInt() else 0xFFFFFFFF.toInt())
    }
    return bmp
}

@Composable
fun Invite(m: Model) = Panel(m, "Your invite") {
    val a = m.account ?: return@Panel
    // One-time by default; the public one is reusable until renewed (ADR-013);
    // an incognito one comes from a new identity of its own (ADR-014).
    var kind by remember { mutableStateOf("once") }
    // `Err` until the invite queue exists, just after the first connect (ADR-023).
    val get = { f: () -> String -> runCatching(f).getOrElse { m.note = it.message ?: "$it"; "" } }
    var invite by remember { mutableStateOf(get { a.invite() }) }
    var nick by remember { mutableStateOf("") }
    // An incognito identity is being made: its invite comes as Event.Invite.
    var making by remember { mutableStateOf(false) }
    val context = LocalContext.current
    Text(
        when (kind) {
            "public" -> "Reusable: anyone with it can ask to add you. Renew it to stop the old one."
            "incognito" -> "Works once, from a new identity used only with them: its own keys and its own name."
            else -> "Works once: show it to one friend, or send them the text."
        },
        style = Tc.small,
    )
    LaunchedEffect(m.readyInvite) {
        m.readyInvite?.let { invite = it; kind = "incognito"; m.readyInvite = null; making = false }
    }
    if (invite.isEmpty()) {
        Text("Connecting to the relay; try again in a moment.", style = Tc.small)
        return@Panel
    }
    Image(
        qr(invite).asImageBitmap(), "invite QR code",
        filterQuality = FilterQuality.None,
        modifier = Modifier.fillMaxWidth().aspectRatio(1f).background(Tc.text).padding(12.dp),
    )
    SelectionContainer { Text(invite, style = Tc.small.copy(color = Tc.text)) }
    Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        Flat("Copy") { copy(context, invite); m.note = "invite copied" }
        Flat("Share", color = Tc.dim) {
            context.startActivity(Intent.createChooser(Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, invite), null))
        }
    }
    Text("Your fingerprint  ${runCatching { a.inviteFingerprint(invite) }.getOrDefault("")}", style = Tc.small)
    Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        when (kind) {
            "public" -> {
                Flat("One-time", color = Tc.dim) { kind = "once"; invite = get { a.invite() } }
                Flat("Renew", color = Tc.dim) { invite = get { a.publicInvite(true) }; if (invite.isNotEmpty()) m.note = "new public invite: the old one no longer works" }
            }
            "incognito" -> Flat("One-time", color = Tc.dim) { kind = "once"; invite = get { a.invite() } }
            else -> {
                Flat("Public", color = Tc.dim) { kind = "public"; invite = get { a.publicInvite(false) } }
                Flat("Revoke unused", color = Tc.dim) { m.note = "${a.revokeInvites()} unused one-time invite(s) revoked"; invite = get { a.invite() } }
            }
        }
    }
    if (kind == "once") {
        Line()
        Text("INCOGNITO", style = Tc.caps)
        Text(
            "A new identity for one contact, so contacts cannot link you. " +
                if (a.tor()) "Over Tor the relay cannot tell it is you." else "Without Tor the relay can link it to you by IP address.",
            style = Tc.small,
        )
        Field(nick, { nick = it }, "Name they will see (empty: random)", Modifier.fillMaxWidth())
        // The invite comes as Event.Invite once its queue exists (ADR-023);
        // until then the button gives way to a line saying so.
        if (making) {
            Text("making a new identity; its invite opens in a moment", style = Tc.small.copy(color = Tc.warn))
        } else {
            Flat("Incognito invite") {
                runCatching { a.incognitoInvite(nick) }
                    .onSuccess { making = true }
                    .onFailure { m.note = it.message ?: "$it" }
            }
        }
    }
}

@Composable
fun Add(m: Model) = Panel(m, "Add contact") {
    val a = m.account ?: return@Panel
    var invite by remember { mutableStateOf("") }
    var error by remember { mutableStateOf("") }
    // ADR-078: a pasted group code turns this into the join consent.
    var join by remember { mutableStateOf<String?>(null) }
    join?.let { code ->
        var nickname by remember(code) { mutableStateOf("") }
        Text("You do not know the group's name yet; it shows once you are in. Members will see your keys and the nickname below. Joining is consent.", style = Tc.small)
        val issuer = runCatching { a.groupCodeIssuer(code) }.getOrNull()
        if (issuer != null) {
            Text("ISSUER'S FINGERPRINT", style = Tc.caps)
            Text(issuer, style = Tc.mono)
        }
        Field(nickname, { nickname = it }, "Your nickname in the group", Modifier.fillMaxWidth())
        Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            Flat("Join group", enabled = nickname.isNotBlank()) {
                runCatching { a.joinGroupWithCode(code, nickname.trim()) }
                    .onSuccess { m.screen = Screen.Chats }
                    .onFailure { error = it.message ?: "$it" }
            }
            Flat("Cancel", color = Tc.dim) { join = null }
        }
        if (error.isNotEmpty()) Text(error, style = Tc.small.copy(color = Tc.warn))
        return@Panel
    }
    val add = { text: String, incognito: Boolean ->
        // ADR-078: a group code is not a contact invite; it joins a group.
        if (text.trim().startsWith("termchat-group:")) {
            if (a.groupCodeIssuer(text.trim()) != null) {
                join = text.trim()
                error = ""
            } else error = "that group code does not parse"
        } else runCatching { a.add(text, incognito) }
            .onSuccess { if (incognito) m.syncPush(); m.screen = Screen.Chat(it) }
            .onFailure { error = it.message ?: "$it" }
    }
    // The camera is used only here, only after this tap (ADR-011).
    val scan = rememberLauncherForActivityResult(ScanContract()) { r -> r.contents?.let { add(it, false) } }
    Text("Scan their code, or paste their invite.", style = Tc.small)
    Flat("Scan QR code") {
        scan.launch(ScanOptions().setDesiredBarcodeFormats(ScanOptions.QR_CODE).setBeepEnabled(false).setPrompt("").setOrientationLocked(false))
    }
    Field(invite, { invite = it }, "termchat:…", Modifier.fillMaxWidth(), singleLine = false)
    Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        Flat("Add", enabled = invite.isNotBlank()) { add(invite, false) }
        Flat("Add incognito", color = Tc.dim, enabled = invite.isNotBlank()) { add(invite, true) }
    }
    Text("Incognito: they get a new identity of yours, used only with them.", style = Tc.small)
    if (m.aiShown()) {
        Line()
        Text("AI CONTACT", style = Tc.caps)
        Text("AI is not a person and never uses end-to-end encryption.", style = Tc.small.copy(color = Tc.warn))
        Flat("Add AI contact") { m.aiForm = true; m.screen = Screen.Settings(4) }
    }
    if (error.isNotEmpty()) Text(error, style = Tc.small.copy(color = Tc.warn))
}

@Composable
fun Bridges(m: Model) = Panel(m, "Tor bridges") {
    val a = m.account ?: return@Panel
    // Starts empty: the saved lines hold secrets and are shown only in part.
    var text by remember { mutableStateOf("") }
    var result by remember { mutableStateOf("") }
    Text(
        "Where Tor is blocked, it can enter through bridges: unlisted relays behind a disguise. " +
            "Get them at bridges.torproject.org or from @GetBridgesBot in Telegram, and paste them here, one per line. " +
            "Saving replaces the list; saving nothing turns bridges off.",
        style = Tc.small,
    )
    for (b in a.bridges()) Text(b, style = Tc.mono)
    Field(text, { text = it }, "obfs4 … / webtunnel … / snowflake …", Modifier.fillMaxWidth(), singleLine = false)
    Flat("Save") {
        m.slow({ a.setBridges(text) }) { r ->
            result = r.fold({ it }, { it.message ?: "$it" })
            if (r.isSuccess) text = ""
        }
    }
    if (result.isNotEmpty()) Text(result, style = Tc.small)
}

@Composable
fun News(m: Model) = Panel(m, "What's new") {
    val a = m.account
    LaunchedEffect(Unit) { a?.newsSeen() }
    val context = LocalContext.current
    a?.update()?.let {
        Text("termchat.app $it is out", style = Tc.name.copy(color = Tc.lime))
        val source = installSource(context)
        Text(
            when (source) {
                Source.PLAY -> "Google Play brings it once Google has checked it, sometimes a few hours later."
                Source.FDROID -> "F-Droid brings it once it has built it."
                Source.OTHER -> "Get the new APK from the releases page on GitHub."
            } + " The button opens it outside termchat.app.",
            style = Tc.mono,
        )
        Flat(
            when (source) {
                Source.PLAY -> "Open Google Play"
                Source.FDROID -> "Open F-Droid"
                Source.OTHER -> "Open releases page"
            },
        ) { openUpdate(context, source) }
        Line()
    }
    val entries = remember {
        // Preserve headings, paragraphs and bullets, and let Compose wrap their text.
        changelog().trim().split(Regex("""\r?\n(?:[ \t]*\r?\n)+|\r?\n(?=## |- )"""))
            .map { entry -> entry.lineSequence().joinToString(" ") { it.trim() } }
    }
    for (entry in entries) {
        when {
            entry.startsWith("## ") -> Text(entry.removePrefix("## "), style = Tc.name, modifier = Modifier.padding(top = 8.dp))
            entry.isBlank() -> {}
            else -> Text(
                entry.replace("**", "").replace("`", ""),
                style = Tc.small.copy(color = Tc.text),
                modifier = Modifier.fillMaxWidth(),
            )
        }
    }
}

@Composable
fun Settings(m: Model, firstTab: Int = 0) = Panel(m, "Settings") {
    val a = m.account ?: return@Panel
    // Rows that read the engine (Connect the open chat at once) redraw on a change.
    @Suppress("UNUSED_EXPRESSION") m.version
    val context = LocalContext.current
    var form by remember { mutableStateOf<String?>(null) }
    var f1 by remember { mutableStateOf("") }
    var f2 by remember { mutableStateOf("") }
    var f3 by remember { mutableStateOf("") }
    var f4 by remember { mutableStateOf("") }
    var f5 by remember { mutableStateOf("") }
    var result by remember { mutableStateOf("") }
    var aiIndex by remember { mutableStateOf(0u) }
    fun open(which: String) { form = which; f1 = ""; f2 = ""; f3 = ""; f4 = ""; f5 = ""; result = "" }
    fun openAi(base: String) { open("ai"); aiIndex = 0u; f1 = base }
    fun openAiEdit(index: UInt, base: String, model: String) { open("ai-edit"); aiIndex = index; f1 = base; f2 = model }
    fun openAiKey(index: UInt) { open("ai-key"); aiIndex = index }
    fun openAiDelete(index: UInt) { open("delete-ai"); aiIndex = index }
    LaunchedEffect(m.aiForm) {
        if (m.aiForm) {
            openAi("")
            m.aiForm = false
        }
    }

    // Backup: written to a private temporary file, copied to where the user picked, then erased.
    val save = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("application/octet-stream")) { uri ->
        uri ?: return@rememberLauncherForActivityResult
        val pw = f2
        val duress = f4.ifEmpty { null }
        val tmp = File(context.cacheDir, "backup")
        m.slow({
            a.backup(tmp.absolutePath, pw, duress)
            // Listed for the duress wipe before a byte reaches the document: a
            // crash after the copy must not leave a copy the wipe skips
            // (audit 2026-12-11, finding 4).
            context.contentResolver.takePersistableUriPermission(
                uri, Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION,
            )
            m.rememberBackup(uri, backupId(tmp.readBytes()))
            context.contentResolver.openOutputStream(uri, "wt")!!.use { o -> tmp.inputStream().use { it.copyTo(o) } }
            // Only now is it where the user chose: the reminder may go.
            a.backupSaved()
        }) { r ->
            tmp.delete()
            f2 = ""; f3 = ""; f4 = ""; f5 = ""
            r.onSuccess {
                result = "Backup written. Move it off this phone, to storage you control: a wipe erases it only while it stays where you saved it, and a cloud keeps copies of its own." +
                    if (duress != null) "\nThe backup's duress password erases it on restore." else ""
                form = null
            }.onFailure { result = it.message ?: "$it" }
        }
    }

    val allow = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { ok -> m.notifyOn(ok) }
    var savePack by remember { mutableStateOf<ByteArray?>(null) }
    val savePackTo = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("text/plain")) { uri ->
        val bytes = savePack
        savePack = null
        if (uri != null && bytes != null) {
            result = runCatching { context.contentResolver.openOutputStream(uri, "wt")!!.use { it.write(bytes) } }
                .fold({ "emoji pack saved" }, { it.message ?: "$it" })
        }
    }
    val addPack = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        uri ?: return@rememberLauncherForActivityResult
        m.slow({
            // One byte past the engine's 64 KiB limit (MAX_PACK_FILE_BYTES), so a
            // wrong pick of a huge file fails there instead of filling memory.
            context.contentResolver.openInputStream(uri)?.use { input ->
                val buf = ByteArray(65_537)
                var n = 0
                while (n < buf.size) {
                    val got = input.read(buf, n, buf.size - n)
                    if (got < 0) break
                    n += got
                }
                buf.copyOf(n)
            } ?: throw java.io.IOException("cannot read pack")
        }) { r ->
            result = r.fold(
                { bytes -> runCatching { a.installEmojiPack(bytes) }.fold({ if (it.added) "emoji pack installed" else "emoji pack is already installed" }, { it.message ?: "$it" }) },
                { it.message ?: "$it" },
            )
            m.changed()
        }
    }
    val activity = LocalContext.current as android.app.Activity
    val startPush = {
        UnifiedPush.tryUseCurrentOrDefaultDistributor(activity) { ok ->
            if (ok) { UnifiedPush.register(context); m.syncPush() }
            else m.note = "Install a UnifiedPush distributor first, for example ntfy."
        }
    }
    val allowThenPush = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { ok ->
        if (ok) startPush() else m.note = "Without notifications a wake-up cannot show anything."
    }
    // Tabs: the page grew too long to scroll (owner, 2026-11-28).
    var tab by rememberSaveable(firstTab) { mutableIntStateOf(firstTab) }
    // Two rows of two: four tabs in a row do not fit a phone in monospace.
    // Rule 18: no AI tab until the setting is on or an AI contact exists.
    val ai = m.aiShown()
    listOf("Appearance", "Notifications", "Security", "About", "AI", "Emoji").withIndex()
        .filter { (i, _) -> ai || i != 4 }.chunked(2).forEach { pair ->
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            pair.forEach { (i, name) ->
                val on = i == tab
                Row(
                    Modifier.weight(1f).border(1.dp, if (on) Tc.lime else Tc.line, corner)
                        .clickable { tab = i }.padding(vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp, Alignment.CenterHorizontally),
                ) {
                    Text(name, style = Tc.mono.copy(color = if (on) Tc.lime else Tc.text), maxLines = 1)
                    if (i == 2 && !a.backedUp()) PixelIcon("dot", Tc.lime, 10.dp)
                }
            }
        }
    }
    if (tab == 0) {
    var showThemes by remember { mutableStateOf(false) }
    var showLooks by remember { mutableStateOf(false) }
    val looks = Tc.looks
    MenuRow("Look: ${Tc.look}", "Fonts and corners; 2000s also brings its own colours") { showLooks = !showLooks }
    if (showLooks) {
        for (l in looks) {
            Row(
                Modifier.fillMaxWidth().clickable { m.useLook(l) }.padding(horizontal = 16.dp, vertical = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Box(Modifier.size(12.dp)) { if (l == Tc.look) PixelIcon("check", Tc.lime) }
                Text(l, style = Tc.mono.copy(color = if (l == Tc.look) Tc.lime else Tc.text), modifier = Modifier.padding(start = 8.dp))
            }
        }
    }
    // The 2000s look has its own colours: no theme to pick.
    if (Tc.look != looks[2]) MenuRow("Colours: ${Tc.theme}", "The same themes as in the terminal") { showThemes = !showThemes }
    if (showThemes && Tc.look != looks[2]) {
        for (t in remember { app.termchat.engine.themes() }) {
            Row(
                Modifier.fillMaxWidth().clickable { m.useTheme(t.name) }.padding(horizontal = 16.dp, vertical = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                // A swatch: background, bubble, accent.
                for (i in listOf(1, 3, 0)) {
                    Box(Modifier.size(18.dp).background(androidx.compose.ui.graphics.Color(0xFF000000 or t.colors[i].toLong())))
                }
                Box(Modifier.padding(start = 12.dp).size(12.dp)) { if (t.name == Tc.theme) PixelIcon("check", Tc.lime) }
                Text(
                    t.name,
                    style = Tc.mono.copy(color = if (t.name == Tc.theme) Tc.lime else Tc.text),
                    modifier = Modifier.padding(start = 8.dp),
                )
            }
        }
    }
    MenuRow("Show formatting: ${if (m.showFormatting) "on" else "off"}", "Display Markdown in messages") {
        m.toggleFormatting()
    }
    MenuRow(
        "AI contacts: ${if (m.aiContactsOn) "on" else "off"}",
        "Chat with an AI model of your choice. AI contacts are not end-to-end encrypted.",
    ) { m.aiContactsOn(!m.aiContactsOn) }
    }
    if (tab == 1) {
    MenuRow(
        "New messages: ${if (m.notify) "on" else "off"}",
        "\"termchat.app: New message\", with no name and no text",
    ) {
        if (m.notify) m.notifyOn(false)
        else if (android.os.Build.VERSION.SDK_INT >= 33) allow.launch(android.Manifest.permission.POST_NOTIFICATIONS)
        else m.notifyOn(true)
    }
    MenuRow(
        "Notification sound",
        "Opens Android's sound choice for the messages channel; the app stores no path",
    ) {
        context.startActivity(
            Intent(android.provider.Settings.ACTION_CHANNEL_NOTIFICATION_SETTINGS)
                .putExtra(android.provider.Settings.EXTRA_APP_PACKAGE, context.packageName)
                .putExtra(android.provider.Settings.EXTRA_CHANNEL_ID, CHANNEL_MESSAGES),
        )
    }
    MenuRow(
        "Delivery receipts: ${if (m.receipts) "on" else "off"}",
        "Contacts see two checks when their message is on your phone. " +
            "The relay can link your conversation by the timing.",
    ) { m.receiptsOn(!m.receipts, m.readReceipts) }
    MenuRow(
        "Read receipts: ${if (m.readReceipts) "on" else "off"}",
        "Contacts see when you read their messages, and you see when they read yours. " +
            "Off: neither.",
    ) { m.receiptsOn(m.receipts, !m.readReceipts) }
    MenuRow(
        "Status: ${if (m.statusEnabled) "on" else "off"}",
        "Set yours with the menu in the chat list; the contacts see it inside the encryption, " +
            "and you see theirs. Off: nothing is shown to anyone.",
    ) { m.statusOn(!m.statusEnabled) }
    MenuRow(
        "Stay connected in the background: ${if (m.stay) "on" else "off"}",
        "Messages arrive while the app is closed. Costs battery, shows a permanent " +
            "\"termchat.app is connected\" notice, and keeps your keys in memory: " +
            "the app no longer locks itself in the background.",
    ) { m.stayOn(!m.stay) }
    MenuRow(
        "Lock after ${m.lockMinutes} min without a touch",
        "Tap to change: 1, 5, 15 or 30 minutes. A longer time gives whoever " +
            "picks up the unlocked phone more time to read.",
    ) { m.nextLock() }
    MenuRow(
        "Wake-ups through UnifiedPush: ${if (m.push != null) "on" else "off"}",
        "Needs a distributor app such as ntfy, with battery optimisation off for it. " +
            "When a message waits, the relay pings " +
            "your push server, and the phone shows \"New message\". The relay keeps the " +
            "push address; the push server sees when you get messages, not from whom.",
    ) {
        if (m.push != null) {
            m.stopPush()
        } else if (android.os.Build.VERSION.SDK_INT >= 33) {
            // A wake-up is shown as a notification: ask for that first.
            allowThenPush.launch(android.Manifest.permission.POST_NOTIFICATIONS)
        } else {
            startPush()
        }
    }
    }
    if (tab == 2) {
    MenuRow("Back up your identity", "Identity and contacts, no messages. Keep it off this phone.", dot = !a.backedUp()) { open("backup") }
    MenuRow("Change password") { open("password") }
    MenuRow("Duress password", "Typing it at unlock erases everything") { open("duress") }
    var showIcons by remember { mutableStateOf(false) }
    MenuRow(
        "App icon: ${m.disguise.label}",
        "Notifications take this name as their title. Android's app list and the top of " +
            "each notification still say termchat.app. Android closes the app when the icon changes.",
    ) { showIcons = !showIcons }
    if (showIcons) {
        for (d in Disguise.entries) {
            Row(
                Modifier.fillMaxWidth().clickable { m.useDisguise(d) }.padding(horizontal = 16.dp, vertical = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Box(Modifier.size(12.dp)) { if (d == m.disguise) PixelIcon("check", Tc.lime) }
                Text(d.label, style = Tc.mono.copy(color = if (d == m.disguise) Tc.lime else Tc.text), modifier = Modifier.padding(start = 8.dp))
            }
        }
    }
    MenuRow(
        "Panic wipe: ${if (m.panic) "on" else "off"}",
        "Hold the title of the chat list for 3 seconds: this phone is erased at once, " +
            "with no question and without telling your contacts. Letting go earlier cancels.",
    ) { m.panicOn(!m.panic) }
    MenuRow("Wipe everything from this phone", color = Tc.danger) { open("wipe") }
    MenuRow(
        "Tor: ${if (a.tor()) "on" else "off"}",
        if (a.tor()) "Only through Tor: the relay does not see your IP" else "Direct: the relay and your provider see your IP",
    ) { result = a.toggleTor(); m.changed() }
    MenuRow(
        "Tor bridges: ${a.bridges().size}",
        "Where Tor itself is blocked: obfs4, webtunnel or snowflake bridges.",
    ) { m.screen = Screen.Bridges }
    MenuRow(
        "Connections: ${if (a.sharedLink()) "one for all contacts" else "one per contact"}",
        if (a.sharedLink()) "Less battery, but the relay sees which queues are yours"
        else "The relay cannot link your contacts' queues by connection; uses more battery",
    ) { result = runCatching { a.setSharedLink(!a.sharedLink()) }.getOrElse { it.message ?: "$it" }; m.changed() }
    MenuRow(
        "Connect the open chat at once: ${if (a.hurryOpen()) "on" else "off"}",
        "With Tor, chats connect over 30 s after unlock so the relay cannot tie them together. " +
            "On: the chat you open skips that wait, and the relay may see which chat you opened.",
    ) { a.setHurryOpen(!a.hurryOpen()); m.changed() }
    }
    if (tab == 3) {
    MenuRow("What's new") { m.screen = Screen.News }
    MenuRow("termchat.app ${app.termchat.engine.version()}", "Your fingerprint ${a.fingerprint()}") {}
    }
    if (tab == 5) {
    Text("Packs travel as encrypted documents and install only after you choose Add pack.", style = Tc.small)
    Flat("Add pack") { addPack.launch(arrayOf("*/*")) }
    val packs = runCatching { a.emojiPacks() }.getOrDefault(emptyList())
    var packAction by remember { mutableStateOf<app.termchat.engine.EmojiPackView?>(null) }
    var forwardHash by remember { mutableStateOf<String?>(null) }
    for (pack in packs) {
        MenuRow(
            "${pack.name} ${if (pack.valid) "" else "— invalid"}",
            "${pack.author} · version ${pack.version} · ${pack.sprites} sprites · ${pack.shortHash}",
        ) { packAction = pack }
    }
    packAction?.let { pack ->
        AlertDialog(onDismissRequest = { packAction = null }, containerColor = Tc.surface, confirmButton = {}, text = {
            Column {
                Flat("Forward", enabled = pack.valid) {
                    forwardHash = pack.hash
                    packAction = null
                }
                Flat("Save", enabled = pack.valid) {
                    runCatching { a.emojiPackFile(pack.hash) }
                        .onSuccess { savePack = it.data; savePackTo.launch(it.name) }
                        .onFailure { result = it.message ?: "$it" }
                    packAction = null
                }
                Flat("Delete", color = Tc.danger) {
                    runCatching { a.deleteEmojiPack(pack.hash) }.onSuccess { result = "emoji pack deleted" }.onFailure { result = it.message ?: "$it" }
                    packAction = null
                    m.changed()
                }
                Flat("Close", color = Tc.dim) { packAction = null }
            }
        })
    }
    forwardHash?.let { hash ->
        AlertDialog(onDismissRequest = { forwardHash = null }, containerColor = Tc.surface, confirmButton = {}, text = {
            Column {
                Text("Forward emoji pack", style = Tc.name)
                for (c in a.contacts().filter { !it.ai }) Flat(c.name) {
                    runCatching { a.forwardEmojiPack(hash, Place.Chat(c.index)) }.onSuccess { result = "emoji pack forwarded" }.onFailure { result = it.message ?: "$it" }
                    forwardHash = null
                }
                for (g in a.groups()) Flat("# ${g.name}") {
                    runCatching { a.forwardEmojiPack(hash, Place.Group(g.index)) }.onSuccess { result = "emoji pack forwarded" }.onFailure { result = it.message ?: "$it" }
                    forwardHash = null
                }
                Flat("Close", color = Tc.dim) { forwardHash = null }
            }
        })
    }
    }
    if (tab == 4) {
    Text("AI is not a person. Everything sent there goes to the provider, without termchat end-to-end encryption.", style = Tc.small.copy(color = Tc.warn))
    Text("A preset fills only the base URL; type the model yourself. HTTPS is required except on localhost.", style = Tc.small)
    for ((label, preset) in listOf(
        "Add AI contact" to AiPreset.CUSTOM,
        "Ollama local" to AiPreset.OLLAMA,
        "OpenRouter" to AiPreset.OPEN_ROUTER,
        "Gemini" to AiPreset.GEMINI,
    )) {
        MenuRow(label) { openAi(a.aiPresetUrl(preset)) }
    }
    val contacts = a.aiContacts()
    if (contacts.isEmpty()) Text("No AI contacts yet.", style = Tc.small)
    for (ai in contacts) {
        Line()
        Text(ai.name, style = Tc.name)
        val (_, second) = aiNotice(ai.baseUrl)
        Text(second, style = Tc.small.copy(color = Tc.warn))
        Text("Model: ${ai.model}", style = Tc.small)
        Text("API key: ${if (ai.keyStored) "stored" else "not stored"}", style = Tc.small)
        if (ai.inFlight) Text("request running", style = Tc.small.copy(color = Tc.warn))
        MenuRow("AI contact enabled: ${if (ai.enabled) "on" else "off"}", "Off: no requests; settings and local history stay until deletion") {
            runCatching { a.setAiEnabled(ai.index, !ai.enabled) }.onFailure { result = it.message ?: "$it" }
            m.changed()
        }
        MenuRow("Edit endpoint and model", "The key, memory and local history stay as they are") {
            openAiEdit(ai.index, ai.baseUrl, ai.model)
        }
        MenuRow("Replace API key", "The saved key is never shown whole again") { openAiKey(ai.index) }
        if (ai.keyStored) MenuRow("Remove API key") {
            runCatching { a.removeAiKey(ai.index) }.onFailure { result = it.message ?: "$it" }
            m.changed()
        }
        MenuRow("Clear memory", "Future requests include nothing before now; the provider may keep what was already sent") {
            runCatching { a.clearAiMemory(ai.index) }
                .onSuccess { result = "AI memory cleared; the provider may keep what was already sent" }
                .onFailure { result = it.message ?: "$it" }
            m.changed()
        }
        MenuRow("Delete AI contact", "Deletes local history, settings and the stored key", color = Tc.danger) { openAiDelete(ai.index) }
    }
    }

    if (result.isNotEmpty() && form == null) Text(result, style = Tc.small.copy(color = Tc.lime))
    val which = form ?: return@Panel
    AlertDialog(
        onDismissRequest = { form = null },
        containerColor = Tc.surface,
        shape = corner,
        title = {
            Text(
                when (which) {
                    "backup" -> "Back up your identity"
                    "password" -> "Change password"
                    "duress" -> "Duress password"
                    "ai" -> "AI contact"
                    "ai-edit" -> "Edit AI contact"
                    "ai-key" -> "AI API key"
                    "delete-ai" -> "Delete AI contact"
                    else -> "Wipe everything"
                },
                style = Tc.name,
            )
        },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                when (which) {
                    "backup" -> {
                        Text("A password for the backup file. Write it down. The duress password is optional: typing it on restore erases this copy instead of opening it.", style = Tc.small)
                        Field(f2, { f2 = it }, "Backup password", Modifier.fillMaxWidth(), secret = true)
                        Field(f3, { f3 = it }, "Repeat", Modifier.fillMaxWidth(), secret = true)
                        Field(f4, { f4 = it }, "Duress password (optional)", Modifier.fillMaxWidth(), secret = true)
                        Field(f5, { f5 = it }, "Repeat duress password", Modifier.fillMaxWidth(), secret = true)
                        Flat("Choose where to save", enabled = !m.busy) {
                            if (f2 != f3 || f4 != f5) result = "passwords do not match" else save.launch("termchat-backup")
                        }
                    }
                    "ai" -> {
                        Text("AI is not a person. Everything sent there goes to the provider at the base URL, without termchat end-to-end encryption.", style = Tc.small.copy(color = Tc.warn))
                        Text("Use a key with the smallest spending limit the provider offers. A localhost Ollama endpoint will normally fail on a phone unless you run and tunnel it yourself.", style = Tc.small)
                        Field(f1, { f1 = it }, "Base URL", Modifier.fillMaxWidth())
                        Field(f2, { f2 = it }, "Model", Modifier.fillMaxWidth())
                        Field(f3, { f3 = it }, "API key (optional)", Modifier.fillMaxWidth(), secret = true)
                        Flat("Save") {
                            runCatching {
                                val index = a.addAi(f1, f2)
                                if (f3.isNotBlank()) a.replaceAiKey(index, f3)
                                index
                            }.onSuccess {
                                f1 = ""; f2 = ""; f3 = ""
                                form = null
                                m.screen = Screen.Chat(it)
                            }.onFailure { result = it.message ?: "$it" }
                            m.changed()
                        }
                    }
                    "ai-edit" -> {
                        Text("A new model or path keeps the key and memory. A new host or port is another provider: saving removes the stored key and clears memory. The provider may keep what was already sent.", style = Tc.small)
                        Field(f1, { f1 = it }, "Base URL", Modifier.fillMaxWidth())
                        Field(f2, { f2 = it }, "Model", Modifier.fillMaxWidth())
                        Flat("Save") {
                            runCatching { a.editAi(aiIndex, f1, f2) }
                                .onSuccess { another -> result = if (another) "Saved. Another provider: its key is removed and memory cleared; add a key if it needs one." else "AI endpoint and model saved"; form = null }
                                .onFailure { result = it.message ?: "$it" }
                            m.changed()
                        }
                    }
                    "ai-key" -> {
                        Text("The key is stored only inside the encrypted state on this phone. It is never shown whole again, never backed up and never synced.", style = Tc.small)
                        Field(f1, { f1 = it }, "API key", Modifier.fillMaxWidth(), secret = true)
                        Flat("Replace") {
                            runCatching { a.replaceAiKey(aiIndex, f1) }
                                .onSuccess { f1 = ""; result = "API key replaced"; form = null }
                                .onFailure { result = it.message ?: "$it" }
                            m.changed()
                        }
                    }
                    "delete-ai" -> {
                        Text("Deletes the pseudo-contact, its local history, settings and the stored key from this phone. The provider may keep what was already sent according to its own policy.", style = Tc.small.copy(color = Tc.warn))
                        Flat("Delete", color = Tc.danger) {
                            runCatching { a.deleteAi(aiIndex) }
                                .onSuccess {
                                    form = null
                                    result = "AI contact deleted"
                                    m.screen = Screen.Chats
                                }
                                .onFailure { result = it.message ?: "$it" }
                            m.changed()
                        }
                    }
                    "password", "duress" -> {
                        val duress = which == "duress"
                        if (duress) Text(
                            "Entering the duress password at unlock silently erases everything and shows the first-run screen. " +
                                "It does NOT help if someone copied the phone first. The code is public, so they may know the feature. " +
                                "Destroying data after seizure can be a crime where you live. Leave it empty to turn it off.",
                            style = Tc.small.copy(color = Tc.warn),
                        )
                        Field(f1, { f1 = it }, "Current password", Modifier.fillMaxWidth(), secret = true)
                        Field(f2, { f2 = it }, if (duress) "Duress password" else "New password", Modifier.fillMaxWidth(), secret = true)
                        Field(f3, { f3 = it }, "Repeat", Modifier.fillMaxWidth(), secret = true)
                        Flat(if (m.busy) "…" else "Save", enabled = !m.busy) {
                            if (f2 != f3) { result = "passwords do not match"; return@Flat }
                            val (cur, new) = f1 to f2
                            m.slow({
                                if (duress) a.setDuress(cur, new.ifEmpty { null })
                                else { a.changePassword(cur, new); "Password changed." }
                            }) { r ->
                        // The passwords leave the screen's memory at once.
                        f1 = ""; f2 = ""; f3 = ""
                        r.onSuccess { result = it; form = null }.onFailure { result = it.message ?: "$it" }
                    }
                        }
                    }
                    else -> {
                        Text(
                            "Erases keys, contacts and history from this phone. No undo.\n" +
                                "WIPE deletes the account: contacts are told you left and the relay deletes your queues.\n" +
                                "MOVED (you restored on another device): erases only this phone and tells nobody.",
                            style = Tc.small.copy(color = Tc.warn),
                        )
                        Field(f1, { f1 = it }, "Type WIPE or MOVED", Modifier.fillMaxWidth())
                        Flat("Wipe", color = Tc.danger) {
                            when (f1.trim()) {
                                "WIPE" -> { form = null; if (a.leave(false)) m.leaving = true }
                                "MOVED" -> { form = null; a.leave(true) }
                                else -> result = "type WIPE or MOVED in capitals"
                            }
                        }
                    }
                }
                if (result.isNotEmpty()) Text(result, style = Tc.small.copy(color = Tc.warn))
            }
        },
        confirmButton = {},
        dismissButton = { Flat("Cancel", color = Tc.dim) { form = null } },
    )
}

/** ADR-028: this new device's link code, to scan or paste on the main one. */
@Composable
fun LinkCode(m: Model) = Panel(m, "Link to my main device") {
    val a = m.account ?: return@Panel
    @Suppress("UNUSED_EXPRESSION") m.version
    // Linked: the code has done its job.
    if (!a.isPrimary()) {
        LaunchedEffect(Unit) { m.screen = Screen.Chats }
        return@Panel
    }
    // Right after setup the relay is not reached yet: ask again each second.
    var code by remember { mutableStateOf("") }
    LaunchedEffect(a) {
        while (code.isEmpty()) {
            runCatching { a.linkCode() }
                .onSuccess { code = it; m.note = "" }
                .onFailure { m.note = it.message ?: "$it"; delay(1000) }
        }
    }
    val context = LocalContext.current
    Text("On your main device: Devices, then scan or paste this code. Then compare the fingerprint both screens show.", style = Tc.small)
    if (code.isEmpty()) return@Panel
    Image(
        qr(code).asImageBitmap(), "link QR code",
        filterQuality = FilterQuality.None,
        modifier = Modifier.fillMaxWidth().aspectRatio(1f).background(Tc.text).padding(12.dp),
    )
    SelectionContainer { Text(code, style = Tc.small.copy(color = Tc.text)) }
    Flat("Copy") { copy(context, code); m.note = "link code copied" }
}

/** ADR-028: our devices on the main one: add, label, remove. */
@Composable
fun Devices(m: Model) = Panel(m, "Devices") {
    val a = m.account ?: return@Panel
    @Suppress("UNUSED_EXPRESSION") m.version
    var code by remember { mutableStateOf("") }
    var error by remember { mutableStateOf("") }
    var renaming by remember { mutableStateOf<UInt?>(null) }
    var removing by remember { mutableStateOf<UInt?>(null) }
    var label by remember { mutableStateOf("") }
    val add = { text: String ->
        runCatching { a.addDevice(text.trim()) }
            .onSuccess { code = ""; error = ""; m.changed() }
            .onFailure { error = it.message ?: "$it" }
    }
    val scan = rememberLauncherForActivityResult(ScanContract()) { r -> r.contents?.let { add(it) } }
    val main = a.isPrimary()
    Text("Up to four, this one included. Contacts write to each of them; labels stay on your own devices.", style = Tc.small)
    if (!main) Text("Your main device adds, renames and removes them.", style = Tc.small)
    a.devices().forEachIndexed { n, d ->
        Row(Modifier.fillMaxWidth().padding(vertical = 6.dp), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text((d.label.ifEmpty { "device" }) + if (d.me) " (this one)" else "", style = Tc.mono)
                Text(d.fingerprint.take(11) + if (d.main) " · MAIN" else "", style = Tc.small)
            }
            if (main) Text("Rename", style = Tc.small.copy(color = Tc.lime), modifier = Modifier.clickable { renaming = n.toUInt(); label = d.label }.padding(8.dp))
            if (main && !d.me) Text("Remove", style = Tc.small.copy(color = Tc.danger), modifier = Modifier.clickable { removing = n.toUInt() }.padding(8.dp))
        }
    }
    if (!main) return@Panel
    Line()
    Text("Add a device: on it, Link to my main device; scan or paste its code here.", style = Tc.small)
    Flat("Scan QR code") {
        scan.launch(ScanOptions().setDesiredBarcodeFormats(ScanOptions.QR_CODE).setBeepEnabled(false).setPrompt("").setOrientationLocked(false))
    }
    Field(code, { code = it }, "termchat-link:…", Modifier.fillMaxWidth(), singleLine = false)
    Flat("Add", enabled = code.isNotBlank()) { add(code) }
    if (error.isNotEmpty()) Text(error, style = Tc.small.copy(color = Tc.warn))
    renaming?.let { row ->
        AlertDialog(
            onDismissRequest = { renaming = null },
            containerColor = Tc.surface,
            shape = corner,
            title = { Text("Rename a device", style = Tc.name) },
            text = { Field(label, { label = it }, "phone, laptop…", Modifier.fillMaxWidth()) },
            confirmButton = {
                Flat("Save") {
                    runCatching { a.setDeviceLabel(row, label) }.onFailure { m.note = it.message ?: "$it" }
                    renaming = null; m.changed()
                }
            },
            dismissButton = { Flat("Cancel", color = Tc.dim) { renaming = null } },
        )
    }
    removing?.let { row ->
        AlertDialog(
            onDismissRequest = { removing = null },
            containerColor = Tc.surface,
            shape = corner,
            title = { Text("Remove a device", style = Tc.name) },
            text = { Text("It keeps what it has, and reads and sends nothing more.", style = Tc.mono) },
            confirmButton = {
                Flat("Remove", color = Tc.danger) {
                    runCatching { a.removeDevice(row) }.onFailure { m.note = it.message ?: "$it" }
                    removing = null; m.changed()
                }
            },
            dismissButton = { Flat("Cancel", color = Tc.dim) { removing = null } },
        )
    }
}

// ADR-010, amendment 1: where this app was installed from, read on the phone.
enum class Source { PLAY, FDROID, OTHER }

private val FDROID_INSTALLERS = setOf(
    "org.fdroid.fdroid",
    "org.fdroid.basic",
    "com.looker.droidify",
    "com.machiav3lli.fdroid",
)

private fun installer(context: Context): String? = runCatching {
    val pm = context.packageManager
    if (android.os.Build.VERSION.SDK_INT >= 30) pm.getInstallSourceInfo(context.packageName).installingPackageName
    else @Suppress("DEPRECATION") pm.getInstallerPackageName(context.packageName)
}.getOrNull()

fun installSource(context: Context): Source {
    return when (installer(context)) {
        "com.android.vending" -> Source.PLAY
        in FDROID_INSTALLERS -> Source.FDROID
        else -> Source.OTHER
    }
}

private const val RELEASES = "https://github.com/prophecy1345/termchat.app/releases/latest"

/** Opens the store page or the releases page; nothing is downloaded here. */
fun openUpdate(context: Context, source: Source) {
    fun view(url: String, pkg: String? = null) = Intent(Intent.ACTION_VIEW, android.net.Uri.parse(url))
        .apply { if (pkg != null) setPackage(pkg) }
        .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    val store = when (source) {
        Source.PLAY, Source.FDROID -> view("market://details?id=${context.packageName}", installer(context))
        Source.OTHER -> null
    }
    if (store != null && runCatching { context.startActivity(store) }.isSuccess) return
    runCatching { context.startActivity(view(RELEASES)) }
}
