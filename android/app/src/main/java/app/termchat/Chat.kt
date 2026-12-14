package app.termchat

import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.provider.OpenableColumns
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.runtime.rememberCoroutineScope
import kotlinx.coroutines.launch
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.graphics.asImageBitmap
import app.termchat.engine.AiFilePreviewView
import app.termchat.engine.ContactView
import app.termchat.engine.age
import app.termchat.engine.maxGroupDocumentBytes
import app.termchat.engine.MarkdownBlock
import app.termchat.engine.MessageKey
import app.termchat.engine.MessageView
import app.termchat.engine.Picked
import app.termchat.engine.Place
import app.termchat.engine.ForwardData
import app.termchat.engine.maxDocumentBytes
import app.termchat.engine.reactions
import app.termchat.engine.sizeText
import app.termchat.engine.parseMarkdown

/** ADR-043: the largest document, as in the Rust core; a group takes less. */
private val MAX_FILE = maxDocumentBytes().toInt()
internal val MAX_GROUP_FILE = maxGroupDocumentBytes().toInt()

/**
 * A picked document's name and bytes, at most [limit] (25 MiB, ADR-043): opaque,
 * never opened. Slow storage (a cloud provider) blocks: call it off the main thread.
 */
internal fun readDocument(
    context: android.content.Context,
    uri: android.net.Uri,
    limit: Int = MAX_FILE,
): Pair<String, ByteArray> {
    // Review 2026-11d, finding 5: another app's share could name our own
    // private files (file://, or a provider of ours). Only another app's
    // content goes out.
    val authority = uri.authority.orEmpty()
    require(uri.scheme == "content" && authority.isNotEmpty() && !authority.startsWith(context.packageName)) {
        "this file cannot be shared"
    }
    val r = context.contentResolver
    val name = r.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use {
        if (it.moveToFirst()) it.getString(0) else null
    } ?: "file"
    val bytes = r.openInputStream(uri)!!.use { s ->
        val out = java.io.ByteArrayOutputStream()
        val buf = ByteArray(8192)
        while (true) {
            val n = s.read(buf)
            if (n < 0) break
            out.write(buf, 0, n)
            if (out.size() > limit) error("documents are limited to ${limit shr 20} MiB here")
        }
        out.toByteArray()
    }
    return name to bytes
}

/** Writes a received document where the user picked; off the main thread. */
internal fun writeDocument(context: android.content.Context, uri: android.net.Uri, bytes: ByteArray) =
    runCatching { context.contentResolver.openOutputStream(uri, "wt")!!.use { it.write(bytes) } }

/** ADR-025: the seven reactions as arcade sprites, from the Rust core. */
internal val REACTIONS = reactions()

private data class AiFileAsk(
    val preview: AiFilePreviewView,
    val contact: UInt,
    val instruction: String,
    val usesComposer: Boolean,
)

@Composable
private fun AiFileConfirm(m: Model, ask: AiFileAsk, clearComposer: () -> Unit, onCancel: () -> Unit, onSent: () -> Unit) {
    val a = m.account ?: return onCancel()
    val cancel = {
        runCatching { a.cancelAiFile(ask.preview.token) }
        onCancel()
    }
    DisposableEffect(ask.preview.token) {
        onDispose { runCatching { a.cancelAiFile(ask.preview.token) } }
    }
    AlertDialog(
        onDismissRequest = cancel,
        containerColor = Tc.surface,
        shape = corner,
        title = { Text("Send file to AI", style = Tc.name) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text("File: ${ask.preview.name}", style = Tc.mono)
                Text("Type: ${if (ask.preview.image) "image" else "text"}", style = Tc.mono)
                Text("Source size: ${sizeText(ask.preview.size)}", style = Tc.mono)
                val mime = ask.preview.outputMime
                val size = ask.preview.outputSize
                if (mime != null && size != null) Text("Sent as: $mime, ${sizeText(size)}", style = Tc.mono)
                Text("To: ${ask.preview.contact} at ${ask.preview.host}", style = Tc.mono)
                Text("The file goes to that provider in plaintext; no end-to-end encryption protects it there.", style = Tc.mono.copy(color = Tc.warn))
                Text("No byte leaves this device before you confirm.", style = Tc.small)
            }
        },
        confirmButton = {
            Flat("Send", color = Tc.lime) {
                runCatching { a.sendAiFile(ask.contact, ask.preview.token, ask.instruction) }
                    .onSuccess {
                        if (ask.usesComposer) clearComposer()
                        m.note = ""
                        onSent()
                    }
                    .onFailure {
                        m.note = it.message ?: "$it"
                        runCatching { a.cancelAiFile(ask.preview.token) }
                        onCancel()
                    }
                m.changed()
            }
        },
        dismissButton = { Flat("Cancel", color = Tc.dim) { cancel() } },
    )
}

/** What Send does (ADR-025): answer message `key`, or put new text in our message `key`. By key, since rows move as older messages expire. */
private data class Compose(val key: MessageKey, val edit: Boolean, val label: String)

/** One chat (ADR-011, section 5). */
@Composable
fun Chat(m: Model, index: UInt, ask: String? = null, target: JumpTarget? = null) {
    val a = m.account ?: return
    @Suppress("UNUSED_EXPRESSION") m.version
    val c = a.contacts().firstOrNull { it.index == index } ?: return run { m.screen = Screen.Chats }
    val messages = runCatching { a.messages(index) }.getOrDefault(emptyList())
    // ADR-064: the pin bar and the menu items it drives.
    val canPin = runCatching { a.canPin(index) }.getOrDefault(false)
    val pin = runCatching { a.pinned(index) }.getOrNull()
    // ADR-064: a long press on the pin bar opens the pinned message's menu.
    var pinMenu by remember(index) { mutableStateOf(false) }
    val listState = rememberLazyListState()
    val scope = rememberCoroutineScope()
    // ADR-071/ADR-064: a jump target carries the same short lime frame,
    // whether it came from search, the pin bar or a reminder.
    var jumpMark by remember(index, target) { mutableStateOf(target?.key) }
    var pendingTarget by remember(index, target) { mutableStateOf(target) }
    LaunchedEffect(jumpMark) {
        if (jumpMark != null) {
            kotlinx.coroutines.delay(1200)
            jumpMark = null
        }
    }
    // The draft comes back when the chat opens again, also after a lock.
    var text by remember(index) {
        val saved = runCatching { a.draft(index) }.getOrDefault("")
        mutableStateOf(TextFieldValue(saved, TextRange(saved.length)))
    }
    val focus = remember(index) { FocusRequester() }
    // Asked from the list's long press on Notes: a dialog, or search.
    var dialog by remember { mutableStateOf(ask?.takeIf { it != "search" }) }
    // ADR-077: an opened secret, until its window closes.
    var openSecret by remember { mutableStateOf<String?>(null) }
    // ponytail: by index, so a message that expires meanwhile shifts it; ids if that bites.
    var compose by remember(index) { mutableStateOf<Compose?>(null) }
    val updateText: (TextFieldValue) -> Unit = {
        if (text.text != it.text && compose?.edit != true) a.setDraft(index, it.text)
        text = it
    }
    var unsend by remember(index) { mutableStateOf<MessageKey?>(null) }
    var forwarding by remember(index) { mutableStateOf<MessageKey?>(null) }
    var aiFile by remember(index) { mutableStateOf<AiFileAsk?>(null) }
    var reminding by remember(index) { mutableStateOf<ULong?>(null) }
    // Messages picked to delete on this device, by id and side; `null`: not picking.
    var picked by remember(index) { mutableStateOf<Set<Picked>?>(null) }
    // Search runs here, over what is already on the phone; `null` is off.
    var query by remember(index) { mutableStateOf(if (ask == "search") "" else null) }
    DisposableEffect(index) {
        a.open(index)
        // After a lock `a` is destroyed; calling it would crash the app.
        onDispose { if (m.account === a) a.open(null) }
    }
    LaunchedEffect(m.version) { a.open(index) }
    val context = LocalContext.current

    // ADR-017, ADR-043: a document goes as opaque bytes, read here in full;
    // above 1 MiB it is offered and goes when they ask.
    // Audit 2026-11-30 F8, G8: reading, encrypting and keeping it, all off
    // the main thread; a call on `a` after a lock fails, it does not crash.
    var attachmentRecipient by rememberSaveable { mutableStateOf<String?>(null) }
    val attach = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        val recipient = attachmentRecipient ?: return@rememberLauncherForActivityResult
        attachmentRecipient = null
        uri ?: return@rememberLauncherForActivityResult
        val instruction = text.text
        m.slow({
            val (name, bytes) = readDocument(context, uri)
            try {
                if (c.ai) {
                    a.prepareAiFile(index, name, bytes)
                } else {
                    a.sendFile(index, recipient, name, bytes)
                    null
                }
            } finally {
                bytes.fill(0)
            }
        }) { r ->
            r.onSuccess { preview ->
                if (preview != null) {
                    aiFile = AiFileAsk(preview, index, instruction, true)
                } else {
                    m.note = ""
                }
            }.onFailure { m.note = it.message ?: "$it" }
            m.changed()
        }
    }
    // The received document being saved, by its id (rows move as messages expire):
    // its bytes go where the user picked, then are forgotten.
    var saving by remember(c.fingerprint) { mutableStateOf<UInt?>(null) }
    // ADR-044: the received image open in the viewer, by its id.
    var viewing by remember(c.fingerprint) { mutableStateOf<UInt?>(null) }
    // ADR-046 amendment 1: which notes Notes shows.
    var noteFilter by rememberSaveable { mutableStateOf("all") }
    val save = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("application/octet-stream")) { uri ->
        val msg = saving ?: return@rememberLauncherForActivityResult
        saving = null
        uri ?: return@rememberLauncherForActivityResult
        m.slow({
            writeDocument(context, uri, a.fileBytes(index, c.fingerprint, msg) ?: error("this file is gone")).getOrThrow()
            a.forgetFile(index, c.fingerprint, msg)
        }) { r ->
            r.onSuccess { m.note = "Saved. termchat never opens files; check it before you do." }
                .onFailure { m.note = it.message ?: "$it" }
            m.changed()
        }
    }

    viewing?.let { at ->
        val name = messages.firstOrNull { !it.mine && it.fileId == at }?.fileName ?: "image"
        ImageViewer(
            name,
            load = { DecoderSandbox.decode(context, a.imageBytes(index, c.fingerprint, at), m.imagePixels) },
            onSave = { viewing = null; saving = at; save.launch(name) },
            onClose = { viewing = null },
        )
    }
    Column(Modifier.fillMaxSize()) {
        Header(m, c) { if (it == "search") query = "" else dialog = it }
        Line()
        query?.let { q ->
            Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp), verticalAlignment = Alignment.CenterVertically) {
                Field(q, { query = it }, "Search this chat", Modifier.weight(1f))
                IconTap("close", "Close the search") { query = null }
            }
        }
        // ADR-046 amendment 1: the filters, and only the notes they show.
        if (c.notes) {
            // Amendment 3: a filter tapped again goes back to All; tags sit in one menu.
            val tags = runCatching { a.noteTags() }.getOrDefault(emptyList())
            val tag = noteFilter.takeIf { it.startsWith("#") }
            // The last note with this tag is gone: nothing left to show under it.
            if (tag != null && tags.none { "#${it.tag}" == tag }) noteFilter = "all"
            val pick = { key: String -> noteFilter = if (noteFilter == key) "all" else key }
            Row(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(horizontal = 12.dp, vertical = 6.dp), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                listOf("all" to "All", "favorites" to "Favorites", "links" to "Links").forEach { (key, label) ->
                    Flat(label, color = if (noteFilter == key) Tc.lime else Tc.dim) { pick(key) }
                }
                if (tags.isNotEmpty()) {
                    var open by remember { mutableStateOf(false) }
                    Box {
                        Flat(tag ?: "By Tags", color = if (tag != null) Tc.lime else Tc.dim) { open = true }
                        DropdownMenu(open, { open = false }, containerColor = Tc.surface) {
                            tags.forEach { t ->
                                DropdownMenuItem({ Text("#${t.tag} ${t.count}", style = Tc.mono.copy(color = if (tag == "#${t.tag}") Tc.lime else Tc.text)) }, { open = false; pick("#${t.tag}") })
                            }
                        }
                    }
                    if (tag != null) IconTap("close", "Show every note") { noteFilter = "all" }
                }
            }
        }
        val kept = if (c.notes) runCatching { a.notesShown(noteFilter) }.getOrDefault(emptyList()).map { it.toInt() }.toSet() else null
        val all = messages.withIndex().toList().filter { kept == null || it.index in kept }
        val matching = remember(index, query, m.version) {
            query?.takeIf { it.isNotBlank() }?.let { q ->
                runCatching { a.searchRows(index, q) }.getOrDefault(emptyList()).map { it.toInt() }.toSet()
            }
        }
        val shown = matching?.let { rows -> all.filter { it.index in rows } } ?: all
        // A Notes hit is in global search even when this filter hides it:
        // opening it must show the row it means to highlight.
        LaunchedEffect(pendingTarget, noteFilter, messages.size) {
            val wanted = pendingTarget
            if (!c.notes || wanted == null || noteFilter == "all") return@LaunchedEffect
            val inHistory = messages.any { sameMessageKey(messageKeyOf(it), wanted.key) }
            val inShown = all.any { sameMessageKey(messageKeyOf(it.value), wanted.key) }
            if (inHistory && !inShown) noteFilter = "all"
        }
        LaunchedEffect(pendingTarget, noteFilter, shown.size) {
            val wanted = pendingTarget ?: return@LaunchedEffect
            val pos = targetPosition(shown.asReversed(), wanted)
            if (pos >= 0) {
                listState.animateScrollToItem(pos)
                pendingTarget = null
            } else if (messages.none { sameMessageKey(messageKeyOf(it), wanted.key) }) {
                pendingTarget = null
            }
        }
        // ADR-064: the pinned message over the list; a tap scrolls to it.
        pin?.let { pin ->
            val pos = shown.asReversed().indexOfFirst {
                sameMessageKey(messageKeyOf(it.value), pin.key)
            }
            val jump = {
                if (pos >= 0) {
                    jumpMark = pin.key
                    scope.launch { listState.animateScrollToItem(pos) }
                }
            }
            PinBar(pin, parse = { a.parseMarkdown(it) }, onLongPress = { jump(); pinMenu = true }) { jump() }
        }
        LazyColumn(
            Modifier.weight(1f).fillMaxWidth().padding(horizontal = 12.dp),
            reverseLayout = true,
            state = listState,
            verticalArrangement = Arrangement.spacedBy(10.dp),
            contentPadding = PaddingValues(vertical = 12.dp),
        ) {
            items(shown.asReversed()) { (_, msg) ->
                val key = messageKeyOf(msg)
                val act: (String) -> Unit = { what ->
                    when (what) {
                        "answer" -> compose = Compose(key, false, msg.text.lineSequence().first())
                        "edit" -> { compose = Compose(key, true, ""); text = TextFieldValue(msg.text, TextRange(msg.text.length)); a.setDraft(index, "") }
                        "delete" -> unsend = key
                        "copy" -> copySensitive(context, msg.text)
                        "forward" -> forwarding = key
                        "ask-pack" -> a.missingEmojiPack(msg.text)?.split('/')?.let { (p, n) ->
                            runCatching { a.askEmojiPack(index, p, n) }
                                .onSuccess { m.note = "asked for the emoji pack" }
                                .onFailure { m.note = it.message ?: "$it" }
                            m.changed()
                        }
                        "add-pack" -> msg.fileId?.let { id ->
                            runCatching { a.installEmojiPack(a.fileBytes(index, c.fingerprint, id) ?: error("this file is gone")) }
                                .onSuccess { m.note = if (it.added) "emoji pack installed" else "emoji pack is already installed" }
                                .onFailure { m.note = it.message ?: "$it" }
                            m.changed()
                        }
                        "remind" -> reminding = msg.id
                        "pin" -> {
                            runCatching { a.pinMessage(index, key) }.onFailure { m.note = it.message ?: "$it" }
                            m.changed()
                        }
                        "unpin" -> {
                            runCatching { a.unpin(index) }.onFailure { m.note = it.message ?: "$it" }
                            m.changed()
                        }
                        "pick" -> msg.id?.let { id ->
                            val p = Picked(id, msg.mine)
                            val now = picked.orEmpty()
                            // The last one unpicked ends picking.
                            picked = (if (p in now) now - p else now + p).ifEmpty { null }
                        }
                        else -> {
                            // A reaction; the same one again takes it back.
                            val r = what.toUByte()
                            runCatching { a.react(index, key, if (msg.myReaction == r) null else r) }
                                .onFailure { m.note = it.message ?: "$it" }
                            m.changed()
                        }
                    }
                }
                val download = {
                    runCatching { a.downloadFile(index, key) }.onFailure { m.note = it.message ?: "$it" }
                    m.changed()
                }
                val jumping = jumpMark?.let { sameMessageKey(key, it) } == true
                val marked = jumping || (msg.id?.let { Picked(it, msg.mine) in picked.orEmpty() } ?: false)
                Bubble(msg, c.rich, act, showOnce = { runCatching { a.openOnce(index, key) }.onSuccess { openSecret = it }.onFailure { m.note = it.message ?: "$it" }; m.changed() }, canPin = canPin, pinned = pin?.key?.let { sameMessageKey(it, key) } == true, openMenu = pinMenu && pin?.key?.let { sameMessageKey(it, key) } == true, menuShown = { pinMenu = false }, download = download, view = { viewing = msg.fileId }, star = if (c.notes) ({ runCatching { a.toggleStar(key) }.onFailure { m.note = it.message ?: "$it" }; m.changed() }) else null, picking = picked != null, marked = marked, formatted = m.showFormatting && query == null, parse = { a.parseMarkdown(it) }, askPack = !msg.mine && msg.fileName == null && a.missingEmojiPack(msg.text) != null, answer = { line -> runCatching { a.send(index, line) }.onFailure { m.note = it.message ?: "$it" }; m.changed() }, secret = { code, value -> runCatching { a.sendSecret(index, code, value) }.onFailure { m.note = it.message ?: "$it" }; m.changed() }) { keep ->
                    val id = msg.fileId
                    if (id != null) if (keep) {
                        saving = id
                        save.launch(msg.fileName ?: "file")
                    } else {
                        runCatching { a.forgetFile(index, c.fingerprint, id) }
                        m.changed()
                    }
                }
            }
        }
        // ADR-027: their group invites, answered here.
        if (!c.request) a.groupInvites().filter { it.from == index }.forEach { inv ->
            Column(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 6.dp)) {
                Text("Invites you to the group \"${inv.name}\"", style = Tc.mono.copy(color = Tc.warn))
                Row(Modifier.padding(top = 6.dp), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                    Flat("Join") {
                        runCatching { a.acceptGroup(inv.index) }
                            .onSuccess { m.screen = Screen.Group(it) }
                            .onFailure { m.note = it.message ?: "$it" }
                        m.changed()
                    }
                    Flat("Decline", color = Tc.dim) { a.declineGroup(inv.index); m.changed() }
                }
            }
        }
        // ADR-045: an introduction waiting for our answer.
        if (!c.request) runCatching { a.pendingIntro(index) }.getOrNull()?.let { intro ->
            val who = "${intro.nickname}·${intro.fingerprint}"
            Column(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 6.dp)) {
                Text(if (intro.ask) "Wants to introduce you to $who" else "Introduces $who", style = Tc.mono.copy(color = Tc.warn))
                val answer = { what: String ->
                    runCatching { a.answerIntro(index, intro.id, what) }.onFailure { m.note = it.message ?: "$it" }
                    m.changed()
                }
                Row(Modifier.padding(top = 6.dp), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                    if (intro.ask) {
                        Flat("Allow") { answer("allow") }
                        Flat("Incognito", color = Tc.dim) { answer("incognito") }
                        Flat("Decline", color = Tc.dim) { answer("decline") }
                    } else {
                        Flat("Add") {
                            runCatching { a.answerOffer(index, intro.id, true) }
                                .onSuccess { j -> j?.let { m.screen = Screen.Chat(it) } }
                                .onFailure { m.note = it.message ?: "$it" }
                            m.changed()
                        }
                        Flat("Ignore", color = Tc.dim) {
                            runCatching { a.answerOffer(index, intro.id, false) }.onFailure { m.note = it.message ?: "$it" }
                            m.changed()
                        }
                    }
                }
            }
        }
        if (c.request) {
            Row(Modifier.fillMaxWidth().padding(12.dp), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                Flat("Accept") { runCatching { a.accept(index) }; m.changed() }
                Flat("Reject", color = Tc.danger) { dialog = "delete" }
            }
        }
        if (m.note.isNotEmpty()) Text(m.note, style = Tc.small.copy(color = Tc.warn), modifier = Modifier.padding(horizontal = 12.dp))
        // PLAN Q4: what waits to go later, behind one Reminders button.
        LaterStrip(
            runCatching { a.later(index) }.getOrDefault(emptyList()),
            cancel = { n, l ->
                runCatching { a.cancelLater(index, n, l.at, l.text) }.onFailure { m.note = it.message ?: "$it" }
                m.changed()
            },
        ) { l ->
            val key = l.message ?: return@LaterStrip
            val pos = shown.asReversed().indexOfFirst {
                sameMessageKey(messageKeyOf(it.value), key)
            }
            if (pos >= 0) {
                jumpMark = key
                scope.launch { listState.animateScrollToItem(pos) }
            }
        }
        compose?.let { cm ->
            Row(Modifier.fillMaxWidth().padding(start = 12.dp, end = 4.dp, top = 6.dp), verticalAlignment = Alignment.CenterVertically) {
                IconText(
                    if (cm.edit) "edit" else "reply",
                    if (cm.edit) "Editing your message" else "Answering: ${cm.label}",
                    Tc.mono, Tc.lime, Modifier.weight(1f),
                )
                IconTap("close", "Cancel") {
                    if (cm.edit) text = TextFieldValue()
                    compose = null
                }
            }
        }
        picked?.let { p ->
            PickBar(p.size, { dialog = "delete-here" }) { picked = null }
        }
        val closed = c.left || c.blocked || c.needsInvite
        var emoji by remember { mutableStateOf(false) }
        if (picked == null && !closed) FormatBar(
            runCatching { a.emojiSprite(":smile:")?.rows }.getOrNull(),
            if (emoji) {
                {
                    EmojiPicker(runCatching { a.emojiChoices() }.getOrDefault(emptyList())) {
                        updateText(insertEmojiReference(text, it))
                        emoji = false
                        focus.requestFocus()
                    }
                }
            } else null,
            { emoji = !emoji },
            { emoji = false },
        ) { mark ->
            updateText(mark.insert(text))
            focus.requestFocus()
        }
        if (picked == null) Row(Modifier.fillMaxWidth().padding(12.dp), verticalAlignment = Alignment.Bottom, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            // The fading envelope cycles the disappearing timer, like Ctrl+T.
            Column(
                Modifier.size(48.dp).border(1.dp, Tc.line, corner)
                    .semantics { contentDescription = "Disappearing messages: ${span(c.expiresIn)}" }
                    .clickable {
                        runCatching { a.nextTimer(index) }.onSuccess { t ->
                            m.note = if (t == null) "Disappearing messages off"
                            else "New messages disappear after ${span(t)}, on both sides"
                        }
                        m.changed()
                    },
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.Center,
            ) {
                FadingEnvelope(if (c.expiresIn != null) Tc.lime else Tc.dim)
                if (c.expiresIn != null) Text(span(c.expiresIn), style = Tc.small.copy(color = Tc.lime))
            }
            Box(
                Modifier.size(48.dp).border(1.dp, Tc.line, corner)
                    .clickable(enabled = !closed && !c.request) {
                        attachmentRecipient = c.fingerprint
                        attach.launch(arrayOf("*/*"))
                    },
                contentAlignment = Alignment.Center,
            ) { Paperclip(if (closed || c.request) Tc.line else Tc.dim) }
            Field(
                text, updateText,
                when {
                    c.left -> "This contact left"
                    c.blocked -> "Blocked"
                    // ADR-023: from before anonymous queues.
                    c.needsInvite -> "Ask them for a new invite, or send yours"
                    c.ai -> "Message to the AI"
                    else -> "Encrypted message"
                },
                Modifier.weight(1f).heightIn(min = 48.dp).focusRequester(focus), singleLine = false, maxLines = 6,
            )
            // A long press on Send sends a new message later (PLAN Q4).
            var later by remember { mutableStateOf(false) }
            Box {
                Flat(if (compose?.edit == true) "Save" else "Send", enabled = text.text.isNotBlank() && !closed, color = Tc.lime, modifier = Modifier.height(48.dp), onLong = { if (compose == null) later = true }) {
                    runCatching {
                        val cm = compose
                        when {
                            cm == null -> a.send(index, text.text)
                            cm.edit -> a.editMessage(index, cm.key, text.text)
                            else -> a.reply(index, cm.key, text.text)
                        }
                    }
                        .onSuccess { a.setDraft(index, ""); text = TextFieldValue(); compose = null; m.note = ""; m.changed() }
                        .onFailure { m.note = it.message ?: "$it" }
                }
                LaterMenu(later, { later = false }) { at ->
                    runCatching { a.sendLater(index, text.text, at) }
                        .onSuccess { a.setDraft(index, ""); text = TextFieldValue(); m.note = "" }
                        .onFailure { m.note = it.message ?: "$it" }
                    m.changed()
                }
            }
        }
    }
    when (val d = dialog) {
        null -> {}
        "export" -> ExportChat(m, Place.Chat(index)) { dialog = null }
        "clear" -> Confirm(m, "Clear the history?", if (c.notes) "Delete every note here on this device? Your other devices keep theirs. This cannot be undone." else "Delete every message here on this device? The others, and your other devices, keep theirs. What is still on its way stays. This cannot be undone.", "Clear", { dialog = null }) {
            runCatching { a.clearChat(index) }.onFailure { m.note = it.message ?: "$it" }
        }
        "introduce" -> Introduce(m, index) { dialog = null }
        "once" -> SendOnce(m, index) { dialog = null }
        "delete-here" -> Confirm(m, "Delete the selected?", DELETE_HERE, "Delete", { dialog = null }) {
            runCatching { a.deleteHere(index, picked.orEmpty().toList()) }.onFailure { m.note = it.message ?: "$it" }
            picked = null
        }
        else -> ContactDialog(m, c, d) { dialog = null }
    }
    openSecret?.let { ShowOnce(it) { openSecret = null } }
    aiFile?.let { ask ->
        AiFileConfirm(
            m,
            ask,
            clearComposer = {
                a.setDraft(index, "")
                text = TextFieldValue("")
            },
            onCancel = { aiFile = null },
            onSent = { aiFile = null },
        )
    }
    forwarding?.let { at -> ForwardTo(m, Place.Chat(index), at) { forwarding = null } }
    reminding?.let { id -> RemindIn(m, Place.Chat(index), id) { reminding = null } }
    unsend?.let { at ->
        AlertDialog(
            onDismissRequest = { unsend = null },
            containerColor = Tc.surface,
            shape = corner,
            title = { Text(if (c.notes) "Delete the note?" else "Delete the message?", style = Tc.name) },
            text = { Text(if (c.notes) "It goes from your other devices too." else "It goes for both of you. Their app removes it; a copy or screenshot they made stays.", style = Tc.mono) },
            confirmButton = {
                Flat("Delete", color = Tc.danger) {
                    runCatching { a.deleteMessage(index, at) }.onFailure { m.note = it.message ?: "$it" }
                    unsend = null
                    m.changed()
                }
            },
            dismissButton = { Flat("Cancel", color = Tc.dim) { unsend = null } },
        )
    }
}

internal const val DELETE_HERE = "Delete the selected messages here on this device? The others, and your other devices, keep theirs. What is still on its way stays. This cannot be undone."

/** The stable key of a message view; rows move as older messages expire. */
internal fun messageKeyOf(msg: MessageView) = MessageKey(msg.id, msg.mine, msg.at, msg.authorKey)

/** MessageKey is a generated data class; its ByteArray author needs content equality. */
internal fun sameMessageKey(a: MessageKey, b: MessageKey): Boolean {
    val x = a.author
    val y = b.author
    val author = when {
        x == null && y == null -> true
        x == null || y == null -> false
        else -> x.contentEquals(y)
    }
    return a.id == b.id && a.mine == b.mine && a.at == b.at && author
}

/** Position in the reversed, perhaps filtered feed. The row is only a hint:
 * it is used after the stable key matches there, then the key decides. */
internal fun targetPosition(feed: List<IndexedValue<MessageView>>, target: JumpTarget): Int {
    val row = target.row?.toInt()
    if (row != null) {
        val at = feed.indexOfFirst { it.index == row }
        if (at >= 0 && sameMessageKey(messageKeyOf(feed[at].value), target.key)) return at
    }
    return feed.indexOfFirst { sameMessageKey(messageKeyOf(it.value), target.key) }
}

/** Instead of the input while picking: how many, Delete here, Cancel. */
@Composable
internal fun PickBar(n: Int, delete: () -> Unit, cancel: () -> Unit) {
    Row(Modifier.fillMaxWidth().padding(12.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        Text("$n selected", style = Tc.mono.copy(color = Tc.dim), modifier = Modifier.weight(1f))
        Flat("Delete here", enabled = n > 0, color = Tc.danger) { delete() }
        Flat("Cancel", color = Tc.dim) { cancel() }
    }
}

/** To the clipboard, marked sensitive: keyboards and clipboard previews keep it out of sight. */
internal fun copySensitive(context: android.content.Context, text: String) {
    val clip = ClipData.newPlainText("message", text)
    clip.description.extras = android.os.PersistableBundle().apply {
        putBoolean(ClipDescription.EXTRA_IS_SENSITIVE, true)
    }
    context.getSystemService(ClipboardManager::class.java)?.setPrimaryClip(clip)
}

/** Reaction `r` as its arcade sprite with a soft glow (ADR-025). */
@Composable
internal fun Sprite(r: Int, size: Dp) {
    val sprite = REACTIONS.getOrNull(r) ?: return
    val color = Tc.slots.getOrNull(sprite.slot.toInt()) ?: Tc.lime
    Canvas(Modifier.size(size)) {
        val px = this.size.width / 13f
        val p = sprite.pixels
        for (pass in 0..1) {
            for (k in 0 until p.size / 2) {
                val x = (p[2 * k].toInt() + 1) * px
                val y = (p[2 * k + 1].toInt() + 1) * px
                when (pass) {
                    0 -> drawRect(color.copy(alpha = 0.2f), Offset(x - px * 0.6f, y - px * 0.6f), Size(px * 2.2f, px * 2.2f))
                    else -> drawRect(color, Offset(x, y), Size(px, px))
                }
            }
        }
    }
}

/** The switches both the chat menu and a long press in the list offer. */
@Composable
internal fun ContactToggles(m: Model, c: ContactView, item: @Composable (String, () -> Unit) -> Unit) {
    val a = m.account ?: return
    // The menu stays open: each tap picks the next span (owner, 2026-11-23).
    KeepOpen("Mute: ${c.mute}") { runCatching { a.nextMute(c.index) }; m.changed() }
    item("Icon") { m.picking = Place.Chat(c.index) }
    item(if (c.pinned) "Unpin" else "Pin") { runCatching { a.setPinned(c.index, !c.pinned) }; m.changed() }
    item(if (c.archived) "Unarchive" else "Archive") { runCatching { a.setArchived(c.index, !c.archived) }; m.changed() }
    item(if (c.blocked) "Unblock" else "Block") { runCatching { a.setBlocked(c.index, !c.blocked) }; m.changed() }
    if (m.statusEnabled) {
        item("Notify during do not disturb: ${if (c.dndNotify) "on" else "off"}") {
            runCatching { a.setDndNotify(c.index, !c.dndNotify) }; m.changed()
        }
    }
}

/** ADR-046: all Notes needs, in its menu and on a long press in the list. */
@Composable
internal fun NotesMenu(m: Model, c: ContactView, item: @Composable (String, () -> Unit) -> Unit, ask: (String) -> Unit) {
    val a = m.account ?: return
    item("Search") { ask("search") }
    item("Export") { ask("export") }
    item("Disappearing: ${span(c.expiresIn)}") { runCatching { a.nextTimer(c.index) }; m.changed() }
    item("Clear history") { ask("clear") }
    item("Icon") { m.picking = Place.Chat(c.index) }
}


@Composable
internal fun AiMenu(m: Model, c: ContactView, item: @Composable (String, () -> Unit) -> Unit, ask: (String) -> Unit) {
    val a = m.account ?: return
    item("Search") { ask("search") }
    item("Export") { ask("export") }
    item("Rename") { ask("rename") }
    item("Disappearing: ${span(c.expiresIn)}") { runCatching { a.nextTimer(c.index) }; m.changed() }
    KeepOpen("Mute: ${c.mute}") { runCatching { a.nextMute(c.index) }; m.changed() }
    item("Icon") { m.picking = Place.Chat(c.index) }
    item("AI settings") { m.screen = Screen.Settings(4) }
    item("Clear history") { ask("clear") }
    item("Delete") { ask("delete") }
}

@Composable
private fun Header(m: Model, c: ContactView, ask: (String) -> Unit) {
    val a = m.account ?: return
    var menu by remember { mutableStateOf(false) }
    Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 14.dp), verticalAlignment = Alignment.CenterVertically) {
        IconTap("back", "Back to chats") { m.screen = Screen.Chats }
        Avatar(c.name, icon = c.icon)
        Column(Modifier.weight(1f).padding(start = 12.dp)) {
            Text(c.name, style = Tc.name)
            val (state, ok) = when {
                c.notes -> "ONLY ON YOUR DEVICES" to true
                // ADR-059: one line, all three facts: an AI, no end-to-end encryption, where the text goes.
                c.ai -> {
                    val base = runCatching { a.aiSettings(c.index)?.baseUrl ?: "" }.getOrDefault("")
                    val host = runCatching { java.net.URI(base).host }.getOrNull() ?: base
                    "AI · NOT END-TO-END ENCRYPTED · $host" to false
                }
                c.left -> "LEFT" to false
                c.blocked -> "BLOCKED" to false
                c.needsInvite -> "NEEDS A NEW INVITE" to false
                c.verified -> "ENCRYPTED · VERIFIED" to true
                else -> "ENCRYPTED · NOT VERIFIED" to false
            }
            val withStatus = c.status?.let { "$state · ${it.label.uppercase()}" } ?: state
            Text(withStatus, style = Tc.caps.copy(color = if (ok) Tc.lime else Tc.warn))
            // ADR-038: why its messages are not here yet.
            if (c.connecting) Text("CONNECTING…", style = Tc.caps.copy(color = Tc.warn))
            c.incognito?.let { Text("INCOGNITO AS ${it.uppercase()}", style = Tc.caps.copy(color = Tc.dim)) }
        }
        Box {
            IconTap("menu", "Chat menu") { menu = true }
            DropdownMenu(menu, { menu = false }) {
                val item = @Composable { label: String, go: () -> Unit ->
                    DropdownMenuItem({ Text(label, style = Tc.mono) }, { menu = false; go() })
                }
                if (c.notes) NotesMenu(m, c, item, ask) else if (c.ai) AiMenu(m, c, item, ask) else {
                    item("Search") { ask("search") }
                    if (!c.request && !c.left && !c.blocked) item("Send once") { ask("once") }
                    item("Export") { ask("export") }
                    item("Clear history") { ask("clear") }
                    if (!c.request) item("Introduce") { ask("introduce") }
                    item("Safety number") { ask("verify") }
                    item("Rename") { ask("rename") }
                    item("Disappearing: ${span(c.expiresIn)}") { runCatching { a.nextTimer(c.index) }; m.changed() }
                    item("No history: ${if (c.noHistory) "on" else "off"}") { runCatching { a.setNoHistory(c.index, !c.noHistory) }; m.changed() }
                    ContactToggles(m, c, item)
                    item("Report to the relay operator") { ask("report") }
                    item("Delete") { ask("delete") }
                }
            }
        }
    }
}

@Composable
internal fun Bubble(msg: MessageView, rich: Boolean, act: (String) -> Unit, group: Boolean = false, canPin: Boolean = false, pinned: Boolean = false, openMenu: Boolean = false, menuShown: () -> Unit = {}, download: () -> Unit = {}, view: () -> Unit = {}, star: (() -> Unit)? = null, picking: Boolean = false, marked: Boolean = false, formatted: Boolean, parse: (String) -> List<MarkdownBlock>? = { parseMarkdown(it) }, askPack: Boolean = false, answer: (String) -> Unit = {}, secret: (code: String, value: String) -> Unit = { _, _ -> }, openThread: (() -> Unit)? = null, inThread: Boolean = false, canEdit: Boolean = true, showOnce: (() -> Unit)? = null, file: (save: Boolean) -> Unit) {
    if (msg.system) {
        Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
            val box = Modifier.border(1.dp, Tc.line, corner).padding(horizontal = 12.dp, vertical = 6.dp)
            when (val rest = msg.text.removePrefix("⚠ ").takeIf { msg.text.startsWith("⚠ ") }) {
                null -> Text(msg.text, style = Tc.small, modifier = box)
                else -> Row(box, verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    PixelIcon("warning", Tc.warn)
                    Text(rest, style = Tc.small.copy(color = Tc.warn))
                }
            }
        }
        return
    }
    var menu by remember { mutableStateOf(false) }
    val saveBlock = if (msg.saveBlocks.isNotEmpty()) rememberBlockSaver() else null
    // ADR-064: asked from the pin bar's long press.
    LaunchedEffect(openMenu) { if (openMenu) { menu = true; menuShown() } }
    val gone = Tc.mono.copy(color = Tc.dim, fontStyle = FontStyle.Italic)
    Column(Modifier.fillMaxWidth(), horizontalAlignment = if (msg.mine) Alignment.End else Alignment.Start) {
        // ADR-027: in a group, who wrote it.
        msg.author?.let { Text(it, style = Tc.small.copy(color = Tc.slots.getOrNull((msg.authorSlot ?: 11u).toInt()) ?: Tc.lime), modifier = Modifier.padding(start = 2.dp, bottom = 2.dp)) }
        Box {
            Column(
                Modifier
                    .widthIn(max = 300.dp)
                    .background(if (msg.mine) Tc.mine else Tc.theirs, corner)
                    .then(if (marked) Modifier.border(2.dp, Tc.lime, corner) else Modifier)
                    // ADR-025: a long press for answers, reactions, edits and deletes;
                    // while picking, a tap picks.
                    .pointerInput(msg.pointable, picking) {
                        detectTapGestures(
                            onTap = { if (picking && msg.id != null) act("pick") },
                            onLongPress = { if (!picking && !msg.deleted && msg.fileName == null) menu = true },
                        )
                    }
                    .padding(horizontal = 14.dp, vertical = 10.dp),
            ) {
                msg.quote?.let {
                    if (formatted && msg.quoteMarkdown) {
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            PixelIcon("reply", Tc.dim)
                            MarkdownText(it, quote = true, links = !picking, parse = parse)
                        }
                    } else {
                        IconText("reply", it.lineSequence().first(), gone, Tc.dim)
                    }
                }
                when {
                    msg.deleted -> Text(msg.removedBy?.let { "Message removed by $it" } ?: "message deleted", style = gone)
                    msg.fileName != null -> Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        PixelIcon("document", Tc.lime, 14.dp)
                        Text(msg.text, style = Tc.mono)
                    }
                    formatted && msg.poll == null && msg.event == null -> MarkdownText(msg.text, links = !picking, parse = parse)
                    msg.event != null -> Text(msg.text, style = Tc.name.copy(fontSize = 16.sp))
                    else -> Text(msg.text, style = Tc.mono)
                }
                msg.poll?.let { PollChoices(it, msg.mine, picking, act) }
                msg.event?.let { EventChoices(it, msg.mine, picking, act) }
            }
            DropdownMenu(menu, { menu = false }, containerColor = Tc.surface) {
                val item = @Composable { label: String, what: String ->
                    DropdownMenuItem({ Text(label, style = Tc.mono) }, { menu = false; act(what) })
                }
                if (rich && msg.pointable) {
                    // In Notes the star stands for our reaction (ADR-046 amendment 1).
                    if (star == null) Row(Modifier.padding(horizontal = 8.dp)) {
                        REACTIONS.indices.forEach { r ->
                            val on = msg.myReaction?.toInt() == r
                            Box(
                                Modifier.size(38.dp)
                                    .border(1.dp, if (on) Tc.lime else Tc.surface, corner)
                                    .clickable { menu = false; act("$r") },
                                contentAlignment = Alignment.Center,
                            ) { Sprite(r, 28.dp) }
                        }
                    }
                    // ADR-046: a note answers no one; in a thread every answer goes to its root.
                    if (star == null && !inThread) item("Answer", "answer")
                }
                // ADR-046 amendment 1: in Notes, our reaction is a star.
                star?.let { go -> if (msg.mine && !msg.deleted) DropdownMenuItem({ Text(if (msg.myReaction != null) "Unstar" else "Star", style = Tc.mono) }, { menu = false; go() }) }
                // ADR-064: the pinned message offers Unpin, any other Pin.
                if (canPin && rich && msg.pointable) {
                    if (pinned) item("Unpin", "unpin") else item("Pin", "pin")
                }
                if (msg.fileName == null) item("Copy", "copy")
                msg.saveBlocks.forEach { block ->
                    DropdownMenuItem({ Text(block.label, style = Tc.mono) }, {
                        menu = false
                        saveBlock?.invoke(block)
                    })
                }
                if (msg.forwardable) item("Forward", "forward")
                if (askPack) item("Ask for pack", "ask-pack")
                if (msg.remindable && msg.id != null) item("Remind me", "remind")
                if (rich && msg.pointable && msg.mine) {
                    if (canEdit && msg.poll == null && msg.event == null) item("Edit", "edit")
                    item(if (group) "Delete for everyone" else if (star != null) "Delete" else "Delete for both", "delete")
                }
                if (rich && msg.pointable && !msg.mine && msg.moderatorRemovable) item("Delete for everyone", "mod-delete")
                if (msg.id != null && !inThread) item("Select", "pick")
            }
        }
        if (msg.fileUnsaved) {
            Row(Modifier.padding(top = 6.dp), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                // ADR-044: decoded only on this tap, by the Rust engine.
                if (msg.filePicture) Flat("View", color = Tc.lime) { view() }
                if (msg.fileName?.endsWith(".emoji.txt") == true) Flat("Add pack", color = Tc.lime) { act("add-pack") }
                Flat("Save", color = Tc.lime) { file(true) }
                Flat("Discard", color = Tc.dim) { file(false) }
            }
        }
        // ADR-043: nothing comes until they ask; declining frees the sender's copy.
        if (msg.fileOffered) {
            Row(Modifier.padding(top = 6.dp), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                Flat("Download", color = Tc.lime) { download() }
                Flat("Decline", color = Tc.dim) { file(false) }
            }
        }
        // ADR-032 amendment 1: a question from ask, answered in one tap.
        if (msg.answers.size == 2) {
            // One answer per question, however fast the taps.
            var sent by remember(msg.answers) { mutableStateOf(false) }
            Row(Modifier.padding(top = 6.dp), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                Flat("Yes", enabled = !sent, color = Tc.lime) { sent = true; answer(msg.answers[0]) }
                Flat("No", enabled = !sent, color = Tc.dim) { sent = true; answer(msg.answers[1]) }
            }
        }
        // ADR-077: their secret, opened once in its own window.
        if (msg.once && showOnce != null) {
            Row(Modifier.padding(top = 6.dp)) { Flat("Show", color = Tc.lime) { showOnce() } }
        }
        // ADR-051: a question from ask-secret: typed hidden, sent to disappear.
        if (msg.secretCode.isNotEmpty()) {
            var value by remember(msg.secretCode) { mutableStateOf(TextFieldValue("")) }
            var sent by remember(msg.secretCode) { mutableStateOf(false) }
            Field(value, { value = it }, "the secret", Modifier.padding(top = 6.dp).fillMaxWidth(), secret = true)
            Row(Modifier.padding(top = 6.dp), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                Flat("Send secret", enabled = !sent && value.text.isNotEmpty(), color = Tc.lime) {
                    sent = true
                    secret(msg.secretCode, value.text)
                    value = TextFieldValue("")
                }
                Flat("No", enabled = !sent, color = Tc.dim) { sent = true; answer("no ${msg.secretCode}") }
            }
        }
        if (msg.threadReplies > 0u && openThread != null) {
            val n = msg.threadReplies
            Text(
                "$n repl${if (n == 1u) "y" else "ies"} · last ${age(msg.threadLastAt)}",
                style = Tc.small.copy(color = Tc.lime),
                modifier = Modifier.padding(top = 3.dp, start = 2.dp).clickable { openThread() },
            )
        }
        val failed = msg.mine && msg.status !in setOf("sent", "sending", "queued")
        val meta = when {
            failed -> "failed: ${msg.status}"
            msg.mine && msg.status != "sent" -> msg.status
            else -> age(msg.at)
        } + if (msg.edited) " · edited" else ""
        Row(Modifier.padding(top = 3.dp, start = 2.dp, end = 2.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            Text(meta, style = Tc.small.copy(color = if (failed) Tc.danger else Tc.dim))
            // ADR-041: one check sent, two delivered, two in the accent colour read.
            if (msg.mine && msg.status == "sent" && !msg.system) {
                PixelIcon(if (msg.delivered || msg.read) "checks" else "check", if (msg.read) Tc.lime else Tc.dim, 12.dp)
            }
            if (star != null) {
                // ADR-046 amendment 1: a note is starred, not reacted to.
                if (msg.myReaction != null) Text("starred", style = Tc.small.copy(color = Tc.lime))
            } else if (msg.counts.isNotEmpty()) {
                // In a group: each reaction once, with how many chose it.
                msg.counts.forEach {
                    Sprite(it.reaction.toInt(), 18.dp)
                    if (it.count > 1u) Text("${it.count}", style = Tc.small)
                }
            } else {
                // Theirs, then ours.
                listOfNotNull(msg.theirReaction, msg.myReaction).forEach { Sprite(it.toInt(), 18.dp) }
            }
        }
    }
}

/** The timer button's icon: an envelope whose right half has already
 *  crumbled away, for messages that disappear. */
@Composable
private fun FadingEnvelope(color: androidx.compose.ui.graphics.Color) {
    Box(Modifier.size(width = 24.dp, height = 17.dp).drawBehind {
        val w = size.width
        val h = size.height
        val line = Stroke(width = 1.5.dp.toPx())
        // The whole half: left side, top and bottom edges, the flap down to the middle.
        val half = Path().apply {
            moveTo(w * 0.56f, 0f)
            lineTo(0f, 0f)
            lineTo(0f, h)
            lineTo(w * 0.56f, h)
            moveTo(0f, 0f)
            lineTo(w * 0.5f, h * 0.55f)
            lineTo(w * 0.6f, h * 0.44f)
        }
        drawPath(half, color, style = line)
        // Then it breaks up: shorter dashes, then specks that fade out.
        val sw = 1.5.dp.toPx()
        for ((from, to) in listOf(0.64f to 0.72f, 0.79f to 0.84f)) {
            drawLine(color, Offset(w * from, 0f), Offset(w * to, 0f), sw)
            drawLine(color, Offset(w * from, h), Offset(w * to, h), sw)
        }
        drawLine(color, Offset(w * 0.66f, h * 0.36f), Offset(w * 0.71f, h * 0.3f), sw)
        val speck = 0.9.dp.toPx()
        listOf(
            Triple(0.9f, 0f, 0.7f), Triple(0.92f, 1f, 0.6f),
            Triple(0.8f, 0.2f, 0.5f), Triple(0.97f, 0.35f, 0.35f),
            Triple(0.88f, 0.6f, 0.4f), Triple(1f, 0.8f, 0.25f),
        ).forEach { (x, y, alpha) ->
            drawCircle(color.copy(alpha = alpha), speck, Offset(w * x, h * y))
        }
    })
}

@Composable
internal fun ContactDialog(m: Model, c: ContactView, which: String, close: () -> Unit) {
    val a = m.account ?: return
    var input by remember { mutableStateOf("") }
    // ADR-006: exactly the text shown is what goes to the operator, even if
    // more arrives while the dialog is open.
    val reportText = remember { if (which == "report") runCatching { a.reportText(c.index) }.getOrNull() else null }
    // ADR-037: their screen's code, scanned here; the camera only after this tap.
    val code = remember { if (which == "verify") runCatching { a.safetyCode(c.index) }.getOrNull() else null }
    val scan = rememberLauncherForActivityResult(com.journeyapps.barcodescanner.ScanContract()) { r ->
        val scanned = r.contents ?: return@rememberLauncherForActivityResult
        m.note = if (runCatching { a.verifyByCode(c.index, scanned) }.getOrDefault(false)) {
            "The codes match: ${c.name} is verified on this phone."
        } else {
            "This code does NOT match ${c.name}. Nothing changed; do not trust this chat until you find out why."
        }
        m.changed()
        close()
    }
    val (title, body, confirm) = when (which) {
        "verify" -> Triple(
            "Safety number",
            "Compare it with ${c.name} in person or on a call. If it matches, mark verified.\n\n" +
                runCatching { a.safetyNumber(c.index) }.getOrDefault(""),
            if (c.verified) "Mark not verified" else "Mark verified",
        )
        "rename" -> Triple("Rename", "Only you see this name.", "Save")
        "report" -> Triple(
            "Report",
            reportText?.let {
                "The relay operator gets exactly this text, and the contact is blocked:\n\n$it"
            } ?: "Nothing from them to report.",
            "Report and block",
        )
        else -> Triple(
            if (c.ai) "Delete the AI contact?" else "Delete ${c.name}?",
            if (c.ai) "The chat, settings and stored key are removed from this phone. The provider may keep what was already sent." else "The chat and the contact are removed from this phone.",
            "Delete",
        )
    }
    AlertDialog(
        onDismissRequest = close,
        containerColor = Tc.surface,
        shape = corner,
        title = { Text(title, style = Tc.name) },
        text = {
            Column(
                Modifier.verticalScroll(androidx.compose.foundation.rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Text(body, style = Tc.mono)
                if (which == "rename") Field(input, { input = it }, c.name, Modifier.fillMaxWidth())
                if (code != null && code.isNotEmpty()) {
                    Text("Or scan the code on their screen, in front of you. One they send you proves nothing.", style = Tc.small)
                    androidx.compose.foundation.Image(
                        qr(code).asImageBitmap(), "safety number QR code",
                        filterQuality = androidx.compose.ui.graphics.FilterQuality.None,
                        modifier = Modifier.fillMaxWidth().aspectRatio(1f).background(Tc.text).padding(12.dp),
                    )
                    Flat("Scan their code", color = Tc.lime) {
                        scan.launch(
                            com.journeyapps.barcodescanner.ScanOptions().setDesiredBarcodeFormats(com.journeyapps.barcodescanner.ScanOptions.QR_CODE)
                                .setBeepEnabled(false).setPrompt("").setOrientationLocked(false)
                        )
                    }
                }
            }
        },
        confirmButton = {
            Flat(confirm, color = if (which == "delete" || which == "report") Tc.danger else Tc.lime) {
                runCatching {
                    when (which) {
                        "verify" -> a.setVerified(c.index, !c.verified)
                        "rename" -> a.rename(c.index, input)
                        "report" -> reportText?.let { a.report(c.index, it) }
                        else -> { a.delete(c.index); m.screen = Screen.Chats }
                    }
                }.onFailure { m.note = it.message ?: "$it" }
                m.changed()
                close()
            }
        },
        dismissButton = { Flat("Cancel", color = Tc.dim, onClick = close) },
    )
}

/** Where a message goes when forwarded: any chat or group, as a new message of ours. */
@Composable
internal fun ForwardTo(m: Model, from: Place, at: MessageKey, done: () -> Unit) {
    val a = m.account ?: return done()
    val send = { to: Place ->
        runCatching { a.forward(from, at, to) }
            .onSuccess { m.note = "forwarded" }
            .onFailure { m.note = it.message ?: "$it" }
        m.changed()
        done()
    }
    val source = remember(from, at) {
        val messages = when (from) {
            is Place.Chat -> runCatching { a.messages(from.index) }.getOrDefault(emptyList())
            is Place.Group -> runCatching { a.groupMessages(from.index) }.getOrDefault(emptyList())
        }
        messages.firstOrNull { it.id == at.id && it.mine == at.mine && it.at == at.at }
    }
    val file = source?.fileName != null
    var confirmAi by remember { mutableStateOf<ContactView?>(null) }
    var aiFile by remember { mutableStateOf<AiFileAsk?>(null) }
    aiFile?.let { ask ->
        AiFileConfirm(
            m,
            ask,
            clearComposer = {},
            onCancel = { aiFile = null },
            onSent = {
                aiFile = null
                done()
            },
        )
        return
    }
    confirmAi?.let { ai ->
        val whereTo = runCatching { a.aiSettings(ai.index)?.baseUrl ?: "" }.getOrDefault("")
        val (first, second) = aiNotice(whereTo)
        AlertDialog(
            onDismissRequest = { confirmAi = null },
            containerColor = Tc.surface,
            shape = corner,
            title = { Text("Forward to AI", style = Tc.name) },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    Text(first, style = Tc.mono.copy(color = Tc.warn))
                    Text(second, style = Tc.mono.copy(color = Tc.warn))
                    Text("A disappearing local copy is still plain text at the provider.", style = Tc.small.copy(color = Tc.warn))
                }
            },
            confirmButton = { Flat("Forward") { send(Place.Chat(ai.index)) } },
            dismissButton = { Flat("Back", color = Tc.dim) { confirmAi = null } },
        )
        return
    }
    AlertDialog(
        onDismissRequest = done,
        containerColor = Tc.surface,
        shape = corner,
        title = { Text("Forward to", style = Tc.name) },
        text = {
            LazyColumn(Modifier.heightIn(max = 360.dp)) {
                items(a.contacts().filter { !it.request }) { c ->
                    val label = if (c.ai) "${c.name} — sent to the model provider" else c.name
                    Text(label, style = Tc.mono, modifier = Modifier.fillMaxWidth().clickable {
                        if (c.ai) {
                            if (file) {
                                m.slow({
                                    when (val what = a.forwardData(from, at)) {
                                        is ForwardData.File -> {
                                            try {
                                                a.prepareAiFile(c.index, what.name, what.data)
                                            } finally {
                                                what.data.fill(0)
                                            }
                                        }
                                        is ForwardData.Text -> error("nothing here to forward")
                                    }
                                }) { r ->
                                    r.onSuccess { preview -> aiFile = AiFileAsk(preview, c.index, "", false) }
                                        .onFailure { m.note = it.message ?: "$it" }
                                }
                            } else {
                                confirmAi = c
                            }
                        } else {
                            send(Place.Chat(c.index))
                        }
                    }.padding(vertical = 10.dp))
                }
                items(a.groups().filter { !it.left }) { g ->
                    Text("# ${g.name}", style = Tc.mono, modifier = Modifier.fillMaxWidth().clickable { send(Place.Group(g.index)) }.padding(vertical = 10.dp))
                }
            }
        },
        confirmButton = { Flat("Cancel", color = Tc.dim) { done() } },
    )
}

/** PLAN Q4: when to remind us of message [id]; kept only on this phone. */
@Composable
internal fun RemindIn(m: Model, place: Place, id: ULong, done: () -> Unit) {
    val a = m.account ?: return done()
    AlertDialog(
        onDismissRequest = done,
        containerColor = Tc.surface,
        shape = corner,
        title = { Text("Remind me in", style = Tc.name) },
        text = {
            Column {
                LATER.forEach { s ->
                    Text(laterSpan(s), style = Tc.mono, modifier = Modifier.fillMaxWidth().clickable {
                        runCatching { a.remind(place, id, (System.currentTimeMillis() / 1000 + s).toULong()) }
                            .onSuccess { m.note = if (m.notify) "reminder in ${laterSpan(s)}" else "reminder in ${laterSpan(s)}; notifications are off" }
                            .onFailure { m.note = it.message ?: "$it" }
                        m.changed()
                        done()
                    }.padding(vertical = 10.dp))
                }
            }
        },
        confirmButton = { Flat("Cancel", color = Tc.dim) { done() } },
    )
}

/** ADR-045: pick whom contact `index` should meet; that one is asked first. */
@Composable
internal fun Introduce(m: Model, index: UInt, done: () -> Unit) {
    val a = m.account ?: return done()
    val others = a.contacts().filter { it.index != index && !it.request && !it.blocked && !it.left && !it.needsInvite }
    AlertDialog(
        onDismissRequest = done,
        containerColor = Tc.surface,
        shape = corner,
        title = { Text("Introduce to", style = Tc.name) },
        text = {
            Column {
                Text("They are asked first and see this contact's nickname and fingerprint.", style = Tc.small)
                LazyColumn(Modifier.heightIn(max = 360.dp)) {
                    items(others) { c ->
                        Text(c.name, style = Tc.mono, modifier = Modifier.fillMaxWidth().clickable {
                            runCatching { a.introduce(index, c.index) }
                                .onSuccess { m.note = "asked; they answer in their chat" }
                                .onFailure { m.note = it.message ?: "$it" }
                            m.changed()
                            done()
                        }.padding(vertical = 10.dp))
                    }
                }
            }
        },
        confirmButton = { Flat("Cancel", color = Tc.dim) { done() } },
    )
}

/** The chat as a plain text file, after a warning that it is not encrypted. */
@Composable
internal fun ExportChat(m: Model, place: Place, done: () -> Unit) {
    val a = m.account ?: return done()
    val context = LocalContext.current
    val export = remember(place) { runCatching { a.export(place) }.getOrNull() } ?: return done()
    val save = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("text/plain")) { uri ->
        if (uri != null) {
            runCatching { context.contentResolver.openOutputStream(uri, "wt")!!.use { it.write(export.text.toByteArray()) } }
                .onSuccess { m.note = "Exported. The file is not encrypted: delete it when done." }
                .onFailure { m.note = it.message ?: "$it" }
            m.changed()
        }
        done()
    }
    AlertDialog(
        onDismissRequest = done,
        containerColor = Tc.surface,
        shape = corner,
        title = { Text("Export this chat", style = Tc.name) },
        text = { Text("A plain text file, with times in UTC. It is not encrypted: anyone who can open it reads the chat, disappearing messages included. Delete it when you are done.", style = Tc.mono) },
        confirmButton = { Flat("Choose where", color = Tc.lime) { save.launch(export.name) } },
        dismissButton = { Flat("Cancel", color = Tc.dim) { done() } },
    )
}

@Composable
private fun rememberBlockSaver(): (app.termchat.engine.SavedBlock) -> Unit {
    val context = LocalContext.current
    var pending by remember { mutableStateOf<String?>(null) }
    val save = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("text/plain")) { uri ->
        val text = pending
        pending = null
        if (uri != null && text != null) {
            val result = runCatching {
                val stream = context.contentResolver.openOutputStream(uri, "wt") ?: error("Cannot open file")
                stream.use { it.write(text.toByteArray()) }
            }
            android.widget.Toast.makeText(context, if (result.isSuccess) "Block saved" else "Cannot save block", android.widget.Toast.LENGTH_SHORT).show()
        }
    }
    return { block ->
        pending = block.text
        save.launch(block.name)
    }
}

/** ADR-077: a secret for the contact to open once, typed out of sight. */
@Composable
private fun SendOnce(m: Model, index: UInt, close: () -> Unit) {
    val a = m.account ?: return
    var value by remember { mutableStateOf(TextFieldValue("")) }
    var error by remember { mutableStateOf("") }
    AlertDialog(
        onDismissRequest = close,
        containerColor = Tc.surface,
        shape = corner,
        title = { Text("Send once", style = Tc.name) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text("They can open it once. Up to 1024 bytes.", style = Tc.mono)
                Field(value, { value = it }, "the secret", Modifier.fillMaxWidth(), secret = true)
                Text("Your chat keeps only \"Secret sent\" once the relay has it.", style = Tc.small.copy(color = Tc.dim))
                if (error.isNotEmpty()) Text(error, style = Tc.small.copy(color = Tc.danger))
            }
        },
        confirmButton = {
            Flat("Send", enabled = value.text.isNotEmpty(), color = Tc.lime) {
                runCatching { a.sendOnce(index, value.text) }
                    .onSuccess { value = TextFieldValue(""); close() }
                    .onFailure { error = it.message ?: "$it" }
                m.changed()
            }
        },
        dismissButton = { Flat("Cancel", color = Tc.dim, onClick = close) },
    )
}

/** ADR-077: their secret, once. It goes when the window closes or the app leaves the screen. */
@Composable
private fun ShowOnce(text: String, close: () -> Unit) {
    val context = LocalContext.current
    val owner = androidx.lifecycle.compose.LocalLifecycleOwner.current
    DisposableEffect(owner) {
        val watch = androidx.lifecycle.LifecycleEventObserver { _, e ->
            if (e == androidx.lifecycle.Lifecycle.Event.ON_STOP) close()
        }
        owner.lifecycle.addObserver(watch)
        onDispose { owner.lifecycle.removeObserver(watch) }
    }
    AlertDialog(
        onDismissRequest = close,
        containerColor = Tc.surface,
        shape = corner,
        title = { Text("Secret", style = Tc.name) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(text, style = Tc.mono)
                Text("It cannot be opened again.", style = Tc.small.copy(color = Tc.dim))
            }
        },
        confirmButton = { Flat("Close", color = Tc.lime, onClick = close) },
        dismissButton = { Flat("Copy", color = Tc.dim) { copyForAWhile(context, text) } },
    )
}

/** ADR-077: copied marked sensitive, and taken off the clipboard after 30 seconds. */
private fun copyForAWhile(context: android.content.Context, text: String) {
    copySensitive(context, text)
    val clipboard = context.getSystemService(ClipboardManager::class.java) ?: return
    android.os.Handler(android.os.Looper.getMainLooper()).postDelayed({
        // Unreadable from the background on newer Android: then it is cleared anyway.
        val now = runCatching { clipboard.primaryClip?.getItemAt(0)?.text?.toString() }.getOrNull()
        if (now == null || now == text) {
            if (android.os.Build.VERSION.SDK_INT >= 28) clipboard.clearPrimaryClip()
            else clipboard.setPrimaryClip(ClipData.newPlainText("", ""))
        }
    }, 30_000)
}
