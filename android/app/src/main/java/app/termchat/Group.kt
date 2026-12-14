package app.termchat

import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.rememberScrollState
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
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextRange
import androidx.compose.foundation.verticalScroll
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import app.termchat.engine.GroupView
import app.termchat.engine.slowLabel
import app.termchat.engine.slowModes
import app.termchat.engine.MessageKey
import app.termchat.engine.Picked

/** One small private group (ADR-027): like a chat, with members and an admin. */
@Composable
fun Group(m: Model, index: UInt, target: JumpTarget? = null) {
    val a = m.account ?: return
    @Suppress("UNUSED_EXPRESSION") m.version
    val g = a.groups().firstOrNull { it.index == index } ?: return run { m.screen = Screen.Chats }
    // ADR-074: the open channel; GENERAL_CHANNEL until another is chosen.
    val channel = m.groupChannel[g.id] ?: GENERAL_CHANNEL
    val channels = runCatching { a.groupChannels(index) }.getOrDefault(emptyList())
    val repliesOnly = channels.any { it.id == channel && it.repliesOnly }
    val formerIds = channels.filter { it.former }.map { it.id }.toSet()
    val feedOf: (String) -> String = { id -> if (id in formerIds) FORMER_CHANNELS else id }
    // Only the open channel crosses from Rust (audit 2026-12-12, finding 15).
    val messages = runCatching {
        if (channel == FORMER_CHANNELS) a.formerGroupMessages(index) else a.groupChannelMessages(index, channel)
    }.getOrDefault(emptyList())
    // ADR-064: the pin bar and the menu items it drives.
    val canPinGroup = runCatching { a.canPinGroup(index) }.getOrDefault(false)
    val groupPin = runCatching { a.groupPinned(index) }.getOrNull()
    // ADR-064: a long press on the pin bar opens the pinned message's menu.
    var pinMenu by remember(index) { mutableStateOf(false) }
    val savedDraft = {
        val saved = if (channel == FORMER_CHANNELS) "" else runCatching { a.groupChannelDraft(index, channel) }.getOrDefault("")
        TextFieldValue(saved, TextRange(saved.length))
    }
    var text by remember(index, channel) { mutableStateOf(savedDraft()) }
    val focus = remember(index) { FocusRequester() }
    // "members", "invite", "leave", "stepdown", "make:", "unmake:", "hand:" or
    // "handleave:" and a fingerprint (ADR-042), or a member's fingerprint to remove.
    var dialog by remember(index) { mutableStateOf<String?>(null) }
    // An answer or an edit of a message, by key: rows move as older ones expire.
    var compose by remember(index) { mutableStateOf<Triple<MessageKey, Boolean, String>?>(null) }
    val updateText: (TextFieldValue) -> Unit = {
        if (text.text != it.text && compose?.second != true && channel != FORMER_CHANNELS) a.setGroupChannelDraft(index, channel, it.text)
        text = it
    }
    var unsend by remember(index) { mutableStateOf<MessageKey?>(null) }
    var moddelete by remember(index) { mutableStateOf<MessageKey?>(null) }
    var forwarding by remember(index) { mutableStateOf<MessageKey?>(null) }
    var reminding by remember(index) { mutableStateOf<ULong?>(null) }
    var voters by remember(g.id) { mutableStateOf<Pair<String, ULong>?>(null) }
    var changeEvent by remember(g.id) { mutableStateOf<Triple<String, ULong, app.termchat.engine.EventView>?>(null) }
    // Messages picked to delete on this device; `null`: not picking.
    var picked by remember(index) { mutableStateOf<Set<Picked>?>(null) }
    // The LaunchedEffect below opens the channel itself: opening the group
    // first would read #general's unread (audit 2026-12-12, finding 11).
    DisposableEffect(index) {
        onDispose { if (m.account === a) a.openGroup(null) }
    }
    LaunchedEffect(m.version, channel) {
        runCatching {
            if (channel == FORMER_CHANNELS) a.openFormerGroupChannels(index) else a.openGroupChannel(index, channel)
        }.onFailure {
            // ADR-074: the open channel was removed.
            m.groupChannel[g.id] = GENERAL_CHANNEL
            m.note = "the channel is no longer available"
        }
    }
    val fail: (Throwable) -> Unit = { m.note = it.message ?: "$it" }
    val context = androidx.compose.ui.platform.LocalContext.current
    // Documents in the group (ADR-027 amendment), as in a chat.
    // Audit 2026-11-30 F8, G8: off the main thread, and no more than a group takes.
    val attach = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        uri ?: return@rememberLauncherForActivityResult
        m.slow({ readDocument(context, uri, MAX_GROUP_FILE).let { (name, bytes) -> a.sendGroupFileInChannel(index, g.id, channel, name, bytes) } }) { r ->
            r.onSuccess { m.note = "" }.onFailure(fail)
            m.changed()
        }
    }
    var saving by remember { mutableStateOf<UInt?>(null) }
    // ADR-044: the received image open in the viewer.
    var viewing by remember { mutableStateOf<UInt?>(null) }
    val save = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("application/octet-stream")) { uri ->
        val msg = saving ?: return@rememberLauncherForActivityResult
        saving = null
        uri ?: return@rememberLauncherForActivityResult
        m.slow({
            writeDocument(context, uri, a.groupFileBytes(index, msg) ?: error("this file is gone")).getOrThrow()
            a.forgetGroupFile(index, msg)
        }) { r ->
            r.onSuccess { m.note = "Saved. termchat never opens files; check it before you do." }.onFailure(fail)
            m.changed()
        }
    }

    viewing?.let { at ->
        // By the document's id: rows move as messages expire.
        val name = messages.firstOrNull { !it.mine && it.fileId == at }?.fileName ?: "image"
        ImageViewer(
            name,
            load = { DecoderSandbox.decode(context, a.groupImageBytes(index, at), m.imagePixels) },
            onSave = { viewing = null; saving = at; save.launch(name) },
            onClose = { viewing = null },
        )
    }
    Column(Modifier.fillMaxSize()) {
        GroupHeader(m, g, channels, channel) { dialog = it }
        Line()
        // ADR-064: the pinned message over the list; a tap scrolls to it or
        // opens its thread.
        val listState = rememberLazyListState()
        val scope = rememberCoroutineScope()
        // ADR-071/ADR-064: search, pin and reminder jumps share one short lime frame.
        var jumpMark by remember(index, target) { mutableStateOf(target?.key) }
        var pendingTarget by remember(index, target) { mutableStateOf(target) }
        LaunchedEffect(jumpMark) {
            if (jumpMark != null) {
                kotlinx.coroutines.delay(1200)
                jumpMark = null
            }
        }
        val feed = messages.withIndex().filter { !it.value.inThread }.asReversed()
        LaunchedEffect(pendingTarget, feed.size) {
            val wanted = pendingTarget ?: return@LaunchedEffect
            val pos = targetPosition(feed, wanted)
            if (pos >= 0) {
                listState.animateScrollToItem(pos)
                pendingTarget = null
            } else {
                // ADR-074: the target may live in another channel.
                val there = runCatching { a.groupMessages(index) }.getOrDefault(emptyList())
                    .firstOrNull { sameMessageKey(messageKeyOf(it), wanted.key) }
                if (there == null || feedOf(there.channel) == channel) pendingTarget = null
                else m.groupChannel[g.id] = feedOf(there.channel)
            }
        }
        groupPin?.let { pin ->
            // A thread answer: tap and long press both open its thread.
            val jump: (Boolean) -> Unit = jump@{ menu ->
                pin.threadRoot?.let { root ->
                    m.screen = Screen.Thread(index, root, target = JumpTarget(pin.key))
                    return@jump
                }
                val pos = feed.indexOfFirst {
                    sameMessageKey(messageKeyOf(it.value), pin.key)
                }
                if (pos >= 0) {
                    jumpMark = pin.key
                    scope.launch { listState.animateScrollToItem(pos) }
                } else {
                    pendingTarget = JumpTarget(pin.key)
                }
                pinMenu = menu
            }
            PinBar(pin, parse = { runCatching { a.parseMarkdownInGroup(index, it) }.getOrNull() }, onLongPress = { jump(true) }) { jump(false) }
        }
        LazyColumn(
            Modifier.weight(1f).fillMaxWidth().padding(horizontal = 12.dp),
            reverseLayout = true,
            state = listState,
            verticalArrangement = Arrangement.spacedBy(10.dp),
            contentPadding = PaddingValues(vertical = 12.dp),
        ) {
            // W2: a thread's answers live in the thread, not in the group's list.
            items(feed) { (_, msg) ->
                val key = messageKeyOf(msg)
                val jumping = jumpMark?.let { sameMessageKey(key, it) } == true
                Bubble(msg, true, canEdit = !repliesOnly, canPin = canPinGroup, pinned = groupPin?.key?.let { sameMessageKey(it, key) } == true, openMenu = pinMenu && groupPin?.key?.let { sameMessageKey(it, key) } == true, menuShown = { pinMenu = false }, act = { what ->
                    when (what) {
                        // W2: an answer in a group goes into the message's thread; a document keeps a plain answer.
                        "answer" -> {
                            if (msg.fileName == null && msg.id != null) m.screen = Screen.Thread(index, msg.threadRoot ?: key)
                            else compose = Triple(key, false, msg.text.lineSequence().first())
                        }
                        // The channel's draft stays saved while an edit borrows the field.
                        "edit" -> { compose = Triple(key, true, ""); text = TextFieldValue(msg.text, TextRange(msg.text.length)) }
                        "delete" -> unsend = key
                        "mod-delete" -> moddelete = key
                        "copy" -> copySensitive(context, msg.text)
                        "forward" -> forwarding = key
                        "ask-pack" -> a.missingEmojiPack(msg.text)?.split('/')?.let { (p, n) ->
                            runCatching { a.askEmojiPackGroup(index, key, p, n) }
                                .onSuccess { m.note = "asked the author for the emoji pack" }.onFailure(fail)
                            m.changed()
                        }
                        "add-pack" -> msg.fileId?.let { id ->
                            runCatching { a.installEmojiPack(a.groupFileBytes(index, id) ?: error("this file is gone")) }
                                .onSuccess { m.note = if (it.added) "emoji pack installed" else "emoji pack is already installed" }.onFailure(fail)
                            m.changed()
                        }
                        "remind" -> reminding = msg.id
                        "pin" -> {
                            runCatching { a.pinGroupMessage(index, key) }.onFailure(fail)
                            m.changed()
                        }
                        "unpin" -> {
                            runCatching { a.unpinGroup(index) }.onFailure(fail)
                            m.changed()
                        }
                        "voters" -> {
                            val poll = msg.poll
                            val id = msg.id
                            if (poll != null && id != null) voters = poll.author to id
                        }
                        "close-poll" -> {
                            val poll = msg.poll
                            val id = msg.id
                            if (poll != null && id != null) {
                                runCatching { a.closePoll(g.id, poll.author, id) }.onFailure(fail)
                                m.changed()
                            }
                        }
                        "change-event" -> {
                            val event = msg.event
                            val id = msg.id
                            if (event != null && id != null) changeEvent = Triple(event.author, id, event)
                        }
                        "cancel-event" -> {
                            val event = msg.event
                            val id = msg.id
                            if (event != null && id != null) {
                                runCatching { a.cancelEvent(g.id, event.author, id) }.onFailure(fail)
                                m.changed()
                            }
                        }
                        "pick" -> msg.id?.let { id ->
                            val p = Picked(id, msg.mine)
                            val now = picked.orEmpty()
                            // The last one unpicked ends picking.
                            picked = (if (p in now) now - p else now + p).ifEmpty { null }
                        }
                        else -> {
                            val choice = what.removePrefix("vote:").toUByteOrNull()
                            val rsvp = what.removePrefix("rsvp:").toUByteOrNull()
                            val remind = what.removePrefix("event-remind:").toULongOrNull()
                            val poll = msg.poll
                            val event = msg.event
                            val id = msg.id
                            if (rsvp != null && what.startsWith("rsvp:") && event != null && id != null) {
                                runCatching { a.answerEvent(g.id, event.author, id, rsvp) }.onFailure(fail)
                            } else if (remind != null && what.startsWith("event-remind:") && event != null && id != null) {
                                runCatching { a.remindEvent(g.id, event.author, id, remind) }.onFailure(fail)
                            } else if (choice != null && what.startsWith("vote:") && poll != null && id != null) {
                                runCatching { a.togglePollOption(g.id, poll.author, id, choice) }.onFailure(fail)
                            } else if (choice != null && !what.startsWith("vote:")) {
                                runCatching { a.reactGroup(index, key, if (msg.myReaction == choice) null else choice) }.onFailure(fail)
                            }
                            m.changed()
                        }
                    }
                }, group = true, view = { viewing = msg.fileId }, picking = picked != null, marked = jumping || (msg.id?.let { Picked(it, msg.mine) in picked.orEmpty() } ?: false), formatted = m.showFormatting, parse = { runCatching { a.parseMarkdownInGroup(index, it) }.getOrNull() }, askPack = !msg.mine && msg.fileName == null && a.missingEmojiPack(msg.text) != null, openThread = msg.threadRoot?.let { root -> { m.screen = Screen.Thread(index, root) } }) { keep ->
                    val id = msg.fileId
                    if (id != null) if (keep) {
                        saving = id
                        save.launch(msg.fileName ?: "file")
                    } else {
                        runCatching { a.forgetGroupFile(index, id) }
                        m.changed()
                    }
                }
            }
        }
        if (m.note.isNotEmpty()) Text(m.note, style = Tc.small.copy(color = Tc.warn), modifier = Modifier.padding(horizontal = 12.dp))
        // PLAN Q4: what waits to go later, behind one Reminders button.
        LaterStrip(
            runCatching { a.groupLater(index) }.getOrDefault(emptyList()),
            cancel = { n, l ->
                runCatching { a.cancelGroupLater(index, n, l.at, l.text) }.onFailure(fail)
                m.changed()
            },
        ) { l ->
            val key = l.message ?: return@LaterStrip
            l.threadRoot?.let { root -> m.screen = Screen.Thread(index, root, target = JumpTarget(key)); return@LaterStrip }
            val pos = feed.indexOfFirst { sameMessageKey(messageKeyOf(it.value), key) }
            if (pos >= 0) {
                jumpMark = key
                scope.launch { listState.animateScrollToItem(pos) }
            }
        }
        if (!repliesOnly) compose?.let { (_, edit, label) ->
            Row(Modifier.fillMaxWidth().padding(start = 12.dp, end = 4.dp, top = 6.dp), verticalAlignment = Alignment.CenterVertically) {
                IconText(
                    if (edit) "edit" else "reply",
                    if (edit) "Editing your message" else "Answering: $label",
                    Tc.mono, Tc.lime, Modifier.weight(1f),
                )
                IconTap("close", "Cancel") { if (edit) text = savedDraft(); compose = null }
            }
        }
        picked?.let { p ->
            PickBar(p.size, { dialog = "delete-here" }) { picked = null }
        }
        var emoji by remember { mutableStateOf(false) }
        if (!repliesOnly && picked == null && !g.left && g.ownMutedUntil == null) FormatBar(
            runCatching { a.emojiSprite(":smile:")?.rows }.getOrNull(),
            if (emoji) {
                {
                    EmojiPicker(runCatching { a.emojiChoicesInGroup(index) }.getOrDefault(emptyList())) {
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
        if (picked == null && g.ownMutedUntil != null) {
            Row(Modifier.fillMaxWidth().padding(12.dp), verticalAlignment = Alignment.CenterVertically) {
                Text("Muted until ${laterAt(context, g.ownMutedUntil!!)}", style = Tc.mono.copy(color = Tc.warn))
            }
        }
        if (picked == null && channel == FORMER_CHANNELS) {
            Text("Former channels are read-only. Tap the channel name to pick another.", style = Tc.small, modifier = Modifier.padding(12.dp))
        }
        if (picked == null && g.ownMutedUntil == null && repliesOnly) {
            Text("Only admins can post. Reply in a thread.", style = Tc.small, modifier = Modifier.padding(12.dp))
        }
        if (!repliesOnly && picked == null && g.ownMutedUntil == null) SlowLine(m, channels.firstOrNull { it.id == channel })
        if (!repliesOnly && picked == null && g.ownMutedUntil == null && channel != FORMER_CHANNELS) Row(Modifier.fillMaxWidth().padding(12.dp), verticalAlignment = Alignment.Bottom, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            if (g.expiresIn != null) IconText("timer", span(g.expiresIn), Tc.small, Tc.lime)
            Box(
                Modifier.size(48.dp).border(1.dp, Tc.line, corner)
                    .clickable(enabled = !g.left) { attach.launch(arrayOf("*/*")) },
                contentAlignment = Alignment.Center,
            ) { Paperclip(if (g.left) Tc.line else Tc.dim) }
            Field(text, updateText, if (g.left) "You are no longer in this group" else "Encrypted message", Modifier.weight(1f).heightIn(min = 48.dp).focusRequester(focus), singleLine = false, maxLines = 6)
            // A long press on Send sends a new message later (PLAN Q4).
            var later by remember { mutableStateOf(false) }
            Box {
                Flat(if (compose?.second == true) "Save" else "Send", enabled = text.text.isNotBlank() && !g.left, color = Tc.lime, modifier = Modifier.height(48.dp), onLong = { if (compose == null) later = true }) {
                    runCatching {
                        val cm = compose
                        when {
                            cm == null -> a.sendGroupInChannel(index, channel, text.text)
                            cm.second -> a.editGroupMessage(index, cm.first, text.text)
                            else -> a.replyGroup(index, cm.first, text.text)
                        }
                    }.onSuccess {
                        if (compose?.second == true) text = savedDraft()
                        else { a.setGroupChannelDraft(index, channel, ""); text = TextFieldValue() }
                        compose = null; m.note = ""; m.changed()
                    }.onFailure(fail)
                }
                LaterMenu(later, { later = false }) { at ->
                    runCatching { a.sendGroupLaterInChannel(index, channel, text.text, at) }
                        .onSuccess { a.setGroupChannelDraft(index, channel, ""); text = TextFieldValue(); m.note = "" }
                        .onFailure(fail)
                    m.changed()
                }
            }
        }
    }
    when (val d = dialog) {
        null -> {}
        "new-poll" -> NewPoll({ dialog = null }) { question, options, multi ->
            runCatching { a.pollInChannel(g.id, channel, question, options, multi) }.onSuccess { m.changed() }
        }
        "new-event" -> NewEvent(close = { dialog = null }) { title, at, duration, place ->
            runCatching { a.eventInChannel(g.id, channel, title, at, duration, place) }.onSuccess { m.changed() }
        }
        "members" -> Members(m, g, { dialog = it }) { dialog = null }
        "channels" -> Channels(m, g, channel, { m.groupChannel[g.id] = it; compose = null; dialog = null }) { dialog = null }
        "profile" -> GroupProfile(m, g) { dialog = null }
        "pack" -> GroupPackDialog(m, g) { dialog = null }
        "modlog" -> ModLog(m, g) { dialog = null }
        "invite" -> InviteToGroup(m, g) { dialog = null }
        "groupcode" -> GroupCode(m, index, fail) { dialog = null }
        "export" -> ExportChat(m, app.termchat.engine.Place.Group(index)) { dialog = null }
        "clear" -> Confirm(m, "Clear the history?", "Delete every message here on this device? The others, and your other devices, keep theirs. What is still on its way stays. This cannot be undone.", "Clear", { dialog = null }) {
            runCatching { a.clearGroupHistory(index) }.onFailure(fail)
        }
        "delete-here" -> Confirm(m, "Delete the selected?", DELETE_HERE, "Delete", { dialog = null }) {
            runCatching { a.deleteGroupHere(index, picked.orEmpty().toList()) }.onFailure(fail)
            picked = null
        }
        "leave" -> Confirm(m, "Leave the group?", g.leaveNote, "Leave", { dialog = null }) {
            runCatching { a.leaveGroup(index) }.onFailure(fail)
        }
        "stepdown" -> Confirm(m, "Step down?", "You stay a member; the main admin moves the group.", "Step down", { dialog = null }) {
            runCatching { a.stepDown(index) }.onFailure(fail)
        }
        else -> {
            val (what, fp) = if (':' in d) d.substringBefore(':') to d.substringAfter(':') else "remove" to d
            val who = runCatching { a.groupMembers(index) }.getOrDefault(emptyList()).firstOrNull { it.fingerprint == fp }
            val name = who?.name ?: ""
            when (what) {
                "make" -> Confirm(m, "Make $name an admin?", "They can invite their own contacts. Only you remove people, set the timer and make admins. Choose someone you trust: an admin can also cut a member off at the relay.", "Make admin", { dialog = null }) {
                    runCatching { a.makeAdmin(index, fp) }.onFailure(fail)
                }
                "unmake" -> Confirm(m, "Remove $name as admin?", "They stay a member. The group moves to a new queue, so the key they held opens nothing.", "Remove admin", { dialog = null }) {
                    runCatching { a.removeAdmin(index, fp) }.onFailure(fail)
                }
                "makemod" -> Confirm(m, "Make $name a moderator?", "They can remove ordinary members' messages and mute ordinary members. They cannot invite, remove members, pin, or act on admins and other moderators.", "Make moderator", { dialog = null }) {
                    runCatching { a.makeModerator(index, fp) }.onFailure(fail)
                }
                "unmakemod" -> Confirm(m, "Remove $name as moderator?", "They stay a member. Making them an admin or removing them from the group ends the role too.", "Remove moderator", { dialog = null }) {
                    runCatching { a.removeModerator(index, fp) }.onFailure(fail)
                }
                "mute" -> MuteMember(m, index, fp, name, fail) { dialog = null }
                "block" -> {
                    val on = runCatching { a.blockedInGroup(index, fp) }.getOrDefault(false)
                    if (on) Confirm(m, "Unblock $name in your groups?", "Their new posts show again.", "Unblock", { dialog = null }) {
                        runCatching { a.blockInGroup(index, fp, false) }.onSuccess { m.changed() }.onFailure(fail)
                    }
                    else Confirm(m, "Block $name in your groups?", "Their new posts stay hidden in every group of yours, and private requests from them are refused. The group itself keeps working; they are not told.", "Block", { dialog = null }) {
                        runCatching { a.blockInGroup(index, fp, true) }.onSuccess { m.changed() }.onFailure(fail)
                    }
                }
                "report" -> ReportMember(m, index, fp, name, fail) { dialog = null }
                "hand", "handleave" -> Confirm(
                    m, "Hand the group to $name?",
                    "They become the main admin and move the group to a new queue. You can no longer remove people, set the timer or make admins." +
                        if (what == "handleave") " Then you leave the group." else "",
                    "Hand over", { dialog = null },
                ) {
                    runCatching { a.handOverGroup(index, fp, what == "handleave") }.onFailure(fail)
                }
                else -> RemoveMember(m, index, d, name, fail) { dialog = null }
            }
        }
    }
    voters?.let { (author, id) ->
        val poll = messages.firstOrNull { it.id == id && it.poll?.author == author }?.poll
        PollVoters(poll) { voters = null }
    }
    changeEvent?.let { (author, id, event) ->
        NewEvent(
            initialStart = eventTimeText(event.startsAt),
            initialMinutes = event.duration?.let { (it / 60u).toString() } ?: "",
            close = { changeEvent = null },
        ) { _, at, duration, _ ->
            runCatching { a.changeEvent(g.id, author, id, at, duration) }.onSuccess { m.changed() }
        }
    }
    forwarding?.let { at -> ForwardTo(m, app.termchat.engine.Place.Group(index), at) { forwarding = null } }
    reminding?.let { id -> RemindIn(m, app.termchat.engine.Place.Group(index), id) { reminding = null } }
    unsend?.let { at ->
        Confirm(m, "Delete the message?", "It goes for everyone in the group. A copy or screenshot someone made stays.", "Delete", { unsend = null }) {
            runCatching { a.deleteGroupMessage(index, at) }.onFailure(fail)
        }
    }
    moddelete?.let { at ->
        Confirm(m, "Delete the message?", "Apps that accept the removal wipe it and show who removed it. A copy or screenshot someone made stays.", "Delete for everyone", { moddelete = null }) {
            runCatching { a.moderatorDeleteGroupMessage(index, at) }.onFailure(fail)
        }
    }
}

@Composable
private fun GroupCode(m: Model, index: UInt, fail: (Throwable) -> Unit, close: () -> Unit) {
    val a = m.account ?: return
    @Suppress("UNUSED_EXPRESSION") m.version
    // Issue once on open when there is none; the engine refuses what may not be.
    var tried by remember(index) { mutableStateOf(false) }
    if (!tried && runCatching { a.groupJoinCode(index) }.getOrNull() == null) {
        tried = true
        runCatching { a.issueGroupCode(index) }.onFailure(fail)
    }
    val live = runCatching { a.groupJoinCode(index) }.getOrNull()
    val context = androidx.compose.ui.platform.LocalContext.current
    AlertDialog(
        onDismissRequest = close,
        containerColor = Tc.surface,
        shape = corner,
        title = { Text("Group join code", style = Tc.name) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text(
                    "One join per code. Whoever pastes it enters without a contact; you do not confirm. " +
                        "It dies in a day, on a move and when you leave or lose the main admin role.",
                    style = Tc.small,
                )
                if (live != null) {
                    Text(live.text, style = Tc.mono.copy(color = Tc.lime))
                    val left = (live.expiresAt.toLong() - System.currentTimeMillis() / 1000) / 3600
                    Text("dies in about ${maxOf(left, 0)} h", style = Tc.small)
                } else {
                    Text("No live code.", style = Tc.mono)
                }
            }
        },
        confirmButton = {
            if (live != null) Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                Flat("Copy") {
                    val clip = android.content.ClipData.newPlainText("group code", live.text)
                    context.getSystemService(android.content.ClipboardManager::class.java).setPrimaryClip(clip)
                }
                Flat("Revoke") {
                    runCatching { a.revokeGroupCode(index) }.onFailure(fail)
                    close()
                }
            }
        },
        dismissButton = { Flat("Close", color = Tc.dim, onClick = close) },
    )
}

@Composable
private fun ReportMember(m: Model, index: UInt, fp: String, name: String, fail: (Throwable) -> Unit, close: () -> Unit) {
    val a = m.account ?: return
    var text by remember { mutableStateOf("") }
    var error by remember { mutableStateOf("") }
    AlertDialog(
        onDismissRequest = close,
        containerColor = Tc.surface,
        shape = corner,
        title = { Text("Report to the relay operator", style = Tc.name) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text(
                    "In your own words: what did $name do? The text goes to the operator of the relay hosting this group, who reads it. " +
                        "Nothing else is attached: no history, no keys, no names. They get blocked in your groups either way.",
                    style = Tc.small.copy(color = Tc.warn),
                )
                Field(text, { text = it }, "What happened", Modifier.fillMaxWidth(), singleLine = false)
                if (error.isNotEmpty()) Text(error, style = Tc.small.copy(color = Tc.warn))
            }
        },
        confirmButton = {
            Flat("Report and block") {
                if (text.isBlank()) error = "type what happened first"
                else runCatching { a.reportInGroup(index, fp, text.trim()) }
                    .onSuccess { close() }
                    .onFailure(fail)
            }
        },
        dismissButton = { Flat("Cancel", color = Tc.dim, onClick = close) },
    )
}

@Composable
private fun RemoveMember(m: Model, index: UInt, fp: String, name: String, fail: (Throwable) -> Unit, close: () -> Unit) {
    val a = m.account ?: return
    Confirm(m, "Remove $name?", "The group moves to a new queue: they read nothing from now on.", "Remove", close) {
        runCatching { a.removeFromGroup(index, fp) }.onFailure(fail)
    }
}


@Composable
private fun MuteMember(m: Model, index: UInt, fp: String, name: String, fail: (Throwable) -> Unit, close: () -> Unit) {
    val a = m.account ?: return
    val member = runCatching { a.groupMembers(index) }.getOrDefault(emptyList()).firstOrNull { it.fingerprint == fp }
    val context = androidx.compose.ui.platform.LocalContext.current
    AlertDialog(
        onDismissRequest = close,
        containerColor = Tc.surface,
        shape = corner,
        title = { Text("Mute $name?", style = Tc.name) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text("Their app stops offering the input, and apps hide what they write during the timeout. A modified client can still write: this is a cooperative timeout, not a ban.", style = Tc.mono)
                member?.mutedUntil?.let { Text("Muted until ${laterAt(context, it)} now.", style = Tc.small.copy(color = Tc.warn)) }
                // A column: five buttons in one row do not fit a narrow phone.
                listOf("1 hour" to 3600uL, "1 day" to 86400uL, "7 days" to 604800uL).forEach { (label, seconds) ->
                    Flat(label, color = Tc.lime, modifier = Modifier.fillMaxWidth()) {
                        runCatching { a.muteMember(index, fp, seconds) }.onFailure(fail)
                        close()
                    }
                }
            }
        },
        confirmButton = {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                if (member?.mutedUntil != null) Flat("Unmute", color = Tc.warn) {
                    runCatching { a.unmuteMember(index, fp) }.onFailure(fail)
                    close()
                }
                Flat("Close", color = Tc.dim, onClick = close)
            }
        },
    )
}

@Composable
private fun GroupHeader(m: Model, g: GroupView, channels: List<app.termchat.engine.ChannelView>, channel: String, ask: (String) -> Unit) {
    val a = m.account ?: return
    var menu by remember { mutableStateOf(false) }
    // ADR-074, rule 18: with one channel the header stays as it was.
    val offered = channels.size > 1
    val canEdit = runCatching { a.canEditGroupChannels(g.index) }.getOrDefault(false)
    Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 14.dp), verticalAlignment = Alignment.CenterVertically) {
        IconTap("back", "Back to chats") { m.screen = Screen.Chats }
        Avatar("# ${g.name}", icon = g.icon)
        Column(Modifier.weight(1f).padding(start = 12.dp).clickable { ask("members") }) {
            Text(g.name, style = Tc.name)
            Text(groupState(g) + if (g.mainAdmin) " · MAIN ADMIN" else if (g.admin) " · ADMIN" else "", style = Tc.caps.copy(color = if (g.left) Tc.dim else Tc.lime))
            // ADR-038: why its messages are not here yet.
            if (g.connecting) Text("CONNECTING…", style = Tc.caps.copy(color = Tc.warn))
            if (offered) {
                val here = if (channel == FORMER_CHANNELS) "Former channels" else "#" + (channels.firstOrNull { it.id == channel }?.name ?: "general")
                val elsewhere = channels.filter { it.id != channel && !(channel == FORMER_CHANNELS && it.former) }.sumOf { it.unread.toInt() }
                Text(
                    if (elsewhere > 0) "$here · $elsewhere unread elsewhere" else here,
                    style = Tc.mono.copy(color = Tc.lime),
                    modifier = Modifier.clickable(onClickLabel = "Channels") { ask("channels") }.padding(vertical = 4.dp),
                )
            }
        }
        Box {
            IconTap("menu", "Group menu") { menu = true }
            DropdownMenu(menu, { menu = false }) {
                val item = @Composable { label: String, go: () -> Unit ->
                    DropdownMenuItem({ Text(label, style = Tc.mono) }, { menu = false; go() })
                }
                item("Members") { ask("members") }
                if (offered || canEdit) item("Channels") { ask("channels") }
                item("Moderation log") { ask("modlog") }
                // Former channels are read-only (audit 2026-12-12, finding 7).
                if (!g.left && channel != FORMER_CHANNELS && channels.none { it.id == channel && it.repliesOnly }) {
                    item("New poll") { ask("new-poll") }
                    item("New event") { ask("new-event") }
                }
                if (!g.left) item("Your group profile") { ask("profile") }
                // ADR-069, rule 18: only the main admin with a pack to attach, or a group that has one.
                if (runCatching { a.groupPackMenu(g.index) || a.groupPack(g.index) != null }.getOrDefault(false)) item("Group emoji pack") { ask("pack") }
                item("Export") { ask("export") }
                item("Clear history") { ask("clear") }
                if (g.admin) item("Invite") { ask("invite") }
                if (g.mainAdmin) {
                    item("Disappearing: ${span(g.expiresIn)}") {
                        runCatching { a.nextGroupTimer(g.index) }.onFailure { m.note = it.message ?: "$it" }
                        m.changed()
                    }
                }
                KeepOpen("Mute: ${g.mute}") { runCatching { a.nextGroupMute(g.index) }; m.changed() }
                item("Icon") { m.picking = app.termchat.engine.Place.Group(g.index) }
                if (!g.left) item("Leave") { ask("leave") }
            }
        }
    }
}

/** ADR-069: the group's emoji pack; the main admin attaches or removes it, anyone adds it to their packs. */
@Composable
private fun GroupPackDialog(m: Model, g: GroupView, close: () -> Unit) {
    val a = m.account ?: return
    var note by remember { mutableStateOf("") }
    var tick by remember { mutableStateOf(0) }
    val attached = remember(tick) { runCatching { a.groupPack(g.index) }.getOrNull() }
    val main = remember(tick) { runCatching { a.groupPackMenu(g.index) }.getOrDefault(false) }
    val mine = remember(tick) { runCatching { a.emojiPacks() }.getOrDefault(emptyList()).filter { it.valid } }
    AlertDialog(
        onDismissRequest = close,
        containerColor = Tc.surface,
        shape = corner,
        title = { Text("Group emoji pack", style = Tc.name) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text("Everyone in this group sees its sprites here. Nothing is added to your own packs unless you choose Add to my packs.", style = Tc.small)
                if (attached != null) {
                    Text(attached.name, style = Tc.name)
                    Text("${attached.author} · version ${attached.version} · ${attached.sprites} sprites · ${attached.shortHash}", style = Tc.small)
                    Flat("Add to my packs") {
                        note = runCatching { a.addGroupPackToMine(g.index, attached.hash) }
                            .map { if (it.added) "Added ${it.pack.name} to your packs." else "${it.pack.name} is already in your packs." }
                            .getOrElse { it.message ?: "$it" }
                        m.changed()
                    }
                    if (main) Flat("Remove", color = Tc.danger) {
                        note = runCatching { a.detachGroupPack(g.index) }.map { "Removed." }.getOrElse { it.message ?: "$it" }
                        tick++
                        m.changed()
                    }
                } else if (runCatching { a.groupPackNotKept(g.index) }.getOrDefault(false)) {
                    Text("A pack was attached but is not shown here: too many group packs.", style = Tc.small)
                    if (main) Flat("Remove", color = Tc.danger) {
                        note = runCatching { a.detachGroupPack(g.index) }.map { "Removed." }.getOrElse { it.message ?: "$it" }
                        tick++
                        m.changed()
                    }
                } else Text("No pack is attached.", style = Tc.small)
                if (main) {
                    Text("Attach one of your packs", style = Tc.small)
                    for (pack in mine) Flat("${pack.name} v${pack.version} · ${pack.sprites} sprites · ${pack.shortHash}") {
                        note = runCatching { a.attachGroupPack(g.index, pack.hash) }
                            .map { if (it.older == 0u) "Attached." else "Attached. ${it.older} members' apps are older and will see text." }
                            .getOrElse { it.message ?: "$it" }
                        tick++
                        m.changed()
                    }
                }
                if (note.isNotEmpty()) Text(note, style = Tc.small.copy(color = Tc.lime))
            }
        },
        confirmButton = {},
        dismissButton = { IconTap("close", "Close") { close() } },
    )
}

/** ADR-067: our own nickname and icon in this group, for everyone in it. */
@Composable
private fun GroupProfile(m: Model, g: GroupView, close: () -> Unit) {
    val a = m.account ?: return
    val now = runCatching { a.groupProfile(g.index) }.getOrNull()
    var nickname by remember { mutableStateOf(now?.nickname ?: "") }
    var icon by remember { mutableStateOf(now?.icon) }
    var error by remember { mutableStateOf("") }
    AlertDialog(
        onDismissRequest = close,
        containerColor = Tc.surface,
        shape = corner,
        title = { Text("Your group profile", style = Tc.name) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text(
                    "Your name and icon in this group only, for everyone in it. An empty nickname is your roster nickname; the letter is no icon.",
                    style = Tc.small,
                )
                Field(nickname, { if (it.length <= 64) nickname = it }, "Nickname")
                Text("Icon", style = Tc.small)
                Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    val letter = icon == null
                    Box(
                        Modifier.size(36.dp).border(1.dp, if (letter) Tc.lime else Tc.line, corner).clickable { icon = null },
                        contentAlignment = Alignment.Center,
                    ) { Text("Aa", style = Tc.small) }
                    CONTACT_ICONS_LIST.forEachIndexed { n, drawing ->
                        Box(
                            Modifier.size(36.dp).border(1.dp, if (icon?.toInt() == n) Tc.lime else Tc.line, corner).clickable { icon = n.toUByte() },
                            contentAlignment = Alignment.Center,
                        ) { ContactGlyph(drawing.name, Tc.text, 18.dp) }
                    }
                }
                if (error.isNotEmpty()) Text(error, style = Tc.small.copy(color = Tc.warn))
            }
        },
        confirmButton = {
            IconTap("check", "Save") {
                val name = nickname.trim().ifEmpty { null }
                runCatching { a.setGroupProfile(g.index, name, icon) }.onSuccess {
                    m.changed()
                    close()
                }.onFailure { error = it.message ?: "$it" }
            }
        },
        dismissButton = { IconTap("close", "Cancel") { close() } },
    )
}

fun groupState(g: GroupView): String = when {
    g.left -> "NO LONGER A MEMBER"
    g.members == 0u -> "SETTING UP…"
    g.members == 1u -> "1 MEMBER"
    else -> "${g.members} MEMBERS"
}

@Composable
private fun Members(m: Model, g: GroupView, ask: (String) -> Unit, close: () -> Unit) {
    val a = m.account ?: return
    val members = runCatching { a.groupMembers(g.index) }.getOrDefault(emptyList())
    val canEdit = runCatching { a.canEditLabels(g.index) }.getOrDefault(false)
    var editing by remember(g.index) { mutableStateOf<String?>(null) }
    members.firstOrNull { it.fingerprint == editing }?.let { member ->
        var input by remember(member.fingerprint) { mutableStateOf(member.labels.joinToString(", ")) }
        var error by remember { mutableStateOf("") }
        AlertDialog(
            onDismissRequest = { editing = null },
            containerColor = Tc.surface,
            shape = corner,
            title = { Text("Mention labels", style = Tc.name) },
            text = {
                Column {
                    Text(member.name, style = Tc.mono)
                    Field(input, { input = it }, "Comma-separated labels")
                    if (error.isNotEmpty()) Text(error, style = Tc.small.copy(color = Tc.warn))
                }
            },
            confirmButton = {
                Flat("Save") {
                    runCatching { a.setMemberLabels(g.index, member.fingerprint, input) }.onSuccess {
                        editing = null
                        m.changed()
                    }.onFailure { error = it.message ?: "Could not save labels" }
                }
            },
            dismissButton = { Flat("Cancel") { editing = null } },
        )
        return
    }
    AlertDialog(
        onDismissRequest = close,
        containerColor = Tc.surface,
        shape = corner,
        title = { Text("${g.name} · members", style = Tc.name) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text(
                    if (g.admin) "You and the other admins added them. Others see them on your word: compare safety numbers in person."
                    else "The admins added them. Compare safety numbers in person to be sure.",
                    style = Tc.small,
                )
                if (g.mainAdmin) {
                    Flat("Group code") { ask("groupcode") }
                }
                members.forEach { p ->
                    var actions by remember { mutableStateOf(false) }
                    Row(Modifier.fillMaxWidth().border(1.dp, Tc.line, corner).padding(10.dp), verticalAlignment = Alignment.CenterVertically) {
                        // ADR-067: the member's own group icon; none really is the letter.
                        Avatar(p.name, 32.dp, p.icon?.let { CONTACT_ICONS_LIST.getOrNull(it.toInt())?.name })
                        Column(Modifier.weight(1f).padding(start = 10.dp)) {
                            Text(p.name + if (p.me) " (you)" else "", style = Tc.mono)
                            if (p.labels.isNotEmpty()) Text(p.labels.joinToString(" ") { "@$it" }, style = Tc.small)
                            val blocked = !p.me && runCatching { a.blockedInGroup(g.index, p.fingerprint) }.getOrDefault(false)
                            Text(
                                p.fingerprint.take(11) +
                                    (if (p.mainAdmin) " · MAIN ADMIN" else if (p.admin) " · ADMIN" else if (p.moderator) " · MODERATOR" else "") +
                                    (if (p.mutedUntil != null) " · MUTED" else "") +
                                    (if (blocked) " · BLOCKED" else ""),
                                style = Tc.small,
                            )
                        }
                        // ADR-042: the main admin acts on others; a helper steps down.
                        val stepDown = p.me && p.admin && !p.mainAdmin && g.admin
                        val canMute = !p.me && runCatching { a.canMuteMember(g.index, p.fingerprint) }.getOrDefault(false)
                        if ((g.mainAdmin && !p.me) || stepDown || canMute || canEdit || !p.me) Box {
                            IconTap("menu", "Member actions") { actions = true }
                            DropdownMenu(actions, { actions = false }) {
                                val item = @Composable { label: String, go: String ->
                                    DropdownMenuItem({ Text(label, style = Tc.mono) }, { actions = false; ask(go) })
                                }
                                if (canEdit) DropdownMenuItem(
                                    { Text("Mention labels", style = Tc.mono) },
                                    { actions = false; editing = p.fingerprint },
                                )
                                if (stepDown) {
                                    item("Step down", "stepdown")
                                } else {
                                    if (g.mainAdmin && !p.me) {
                                        if (p.admin) item("Remove admin", "unmake:${p.fingerprint}")
                                        else item("Make admin", "make:${p.fingerprint}")
                                        if (!p.admin) {
                                            if (p.moderator) item("Remove moderator", "unmakemod:${p.fingerprint}")
                                            else item("Make moderator", "makemod:${p.fingerprint}")
                                        }
                                        item("Hand over", "hand:${p.fingerprint}")
                                        item("Hand over and leave", "handleave:${p.fingerprint}")
                                        item("Remove", p.fingerprint)
                                    }
                                    if (canMute) item("Mute", "mute:${p.fingerprint}")
                                    if (!p.me) {
                                        val blocked = runCatching { a.blockedInGroup(g.index, p.fingerprint) }.getOrDefault(false)
                                        item(if (blocked) "Unblock in groups" else "Block in groups", "block:${p.fingerprint}")
                                        item("Report and block", "report:${p.fingerprint}")
                                    }
                                }
                            }
                        }
                    }
                }
            }
        },
        confirmButton = { if (g.admin) Flat("Invite") { ask("invite") } },
        dismissButton = { Flat("Close", color = Tc.dim, onClick = close) },
    )
}

@Composable
private fun ModLog(m: Model, g: GroupView, close: () -> Unit) {
    val a = m.account ?: return
    @Suppress("UNUSED_EXPRESSION") m.version
    val rows = runCatching { a.groupModlog(g.index) }.getOrDefault(emptyList())
    val context = androidx.compose.ui.platform.LocalContext.current
    AlertDialog(
        onDismissRequest = close,
        containerColor = Tc.surface,
        shape = corner,
        title = { Text("Moderation log", style = Tc.name) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text("Times are when this device learned the action.", style = Tc.small)
                if (rows.isEmpty()) {
                    Text(
                        "No moderation actions are known yet. The log starts when this device joins the group and starts anew after Clear history or a rejoin.",
                        style = Tc.mono,
                    )
                } else {
                    LazyColumn(Modifier.heightIn(max = 430.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        items(rows) { row ->
                            val text = "${laterAt(context, row.at)} · ${row.actor} · ${row.action}" +
                                (row.subject?.let { " · $it" } ?: "")
                            Text(text, style = Tc.mono.copy(color = if (row.uncertain) Tc.warn else Tc.text))
                        }
                    }
                }
            }
        },
        confirmButton = { Flat("Close", color = Tc.dim, onClick = close) },
    )
}

@Composable
private fun InviteToGroup(m: Model, g: GroupView, close: () -> Unit) {
    val a = m.account ?: return
    val contacts = a.contacts()
    @Suppress("UNUSED_EXPRESSION") m.version
    var error by remember { mutableStateOf("") }
    val rows = runCatching { a.invitable(g.index) }.getOrDefault(emptyList())
    AlertDialog(
        onDismissRequest = close,
        containerColor = Tc.surface,
        shape = corner,
        title = { Text("Invite to the group", style = Tc.name) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text("Your own contacts only. They join from their chat with you.", style = Tc.small)
                if (rows.isEmpty()) Text("No contact to invite.", style = Tc.mono.copy(color = Tc.dim))
                rows.forEach { c ->
                    Row(Modifier.fillMaxWidth().border(1.dp, Tc.line, corner).padding(10.dp), verticalAlignment = Alignment.CenterVertically) {
                        Avatar(c.name, 32.dp, contacts.firstOrNull { it.index == c.index }?.icon)
                        Text(c.name, style = Tc.mono, modifier = Modifier.weight(1f).padding(start = 10.dp))
                        if (c.invited) {
                            IconText("check", "Invited", Tc.small, Tc.lime, Modifier.padding(6.dp))
                        } else {
                            Flat("Invite") {
                                error = runCatching { a.inviteToGroup(g.index, c.index) }.exceptionOrNull()?.message ?: ""
                                m.changed()
                            }
                        }
                    }
                }
                if (error.isNotEmpty()) Text(error, style = Tc.small.copy(color = Tc.danger))
            }
        },
        confirmButton = { Flat("Close", color = Tc.dim, onClick = close) },
    )
}

/** ADR-074 I16: slow mode above a message box, with a once-a-second count after our own post. */
@Composable
fun SlowLine(m: Model, channel: app.termchat.engine.ChannelView?) {
    if (channel == null || channel.slow.toInt() == 0) return
    val wait = channel.slowWait
    if (wait != null) LaunchedEffect(wait) {
        kotlinx.coroutines.delay(1000)
        m.changed()
    }
    Text(
        if (wait != null) "Slow mode: next message in $wait s" else "Slow mode: one message every ${slowLabel(channel.slow)}",
        style = Tc.small.copy(color = Tc.dim),
        modifier = Modifier.padding(start = 12.dp, end = 12.dp, top = 6.dp),
    )
}

/** ADR-074 I16: the main admin's slow mode and speakers for one channel. */
@Composable
private fun ChannelRules(m: Model, g: GroupView, channel: String, close: () -> Unit) {
    val a = m.account ?: return
    val rules = runCatching { a.channelRules(g.index, channel) }.getOrNull() ?: run {
        LaunchedEffect(Unit) { close() }
        return
    }
    val names = runCatching { a.groupMembers(g.index) }.getOrDefault(emptyList()).associate { it.fingerprint to it.name }
    var slow by remember { mutableStateOf(rules.slow) }
    var speakers by remember { mutableStateOf(rules.speakers.toSet()) }
    val label: (UShort) -> String = { if (it.toInt() == 0) "Off" else slowLabel(it) }
    AlertDialog(
        onDismissRequest = close,
        containerColor = Tc.surface,
        shape = corner,
        title = { Text("Channel rules", style = Tc.name) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text("Slow mode", style = Tc.mono)
                FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    slowModes().forEach { s -> Flat(label(s), color = if (s == slow) Tc.lime else Tc.dim) { slow = s } }
                }
                Text("Members wait this long between posts. Admins and moderators do not.", style = Tc.small.copy(color = Tc.dim))
                if (rules.choices.isNotEmpty()) {
                    Text("Speakers post here like admins.", style = Tc.mono)
                    rules.choices.forEach { f ->
                        val on = f in speakers
                        val flip = { speakers = if (on) speakers - f else speakers + f }
                        Row(Modifier.fillMaxWidth().clickable(onClick = flip), verticalAlignment = Alignment.CenterVertically) {
                            androidx.compose.material3.Checkbox(checked = on, onCheckedChange = { flip() })
                            Text(names[f] ?: "someone", style = Tc.mono)
                        }
                    }
                    if (rules.older + rules.unknown > 0u) {
                        Text("Apps older than 0.80 do not show speakers' posts: ${rules.older} members run one, ${rules.unknown} unknown.", style = Tc.small.copy(color = Tc.warn))
                    }
                }
            }
        },
        confirmButton = {
            Flat("Save") {
                // Speakers who left or became admins drop out here.
                runCatching { a.setChannelRules(g.index, channel, slow, speakers.filter { it in rules.choices }) }
                    .onSuccess { m.note = ""; close() }
                    .onFailure { m.note = it.message ?: "$it" }
                m.changed()
            }
        },
        dismissButton = { Flat("Cancel", onClick = close) },
    )
}

@Composable
fun Confirm(m: Model, title: String, body: String, yes: String, close: () -> Unit, go: () -> Unit) {
    AlertDialog(
        onDismissRequest = close,
        containerColor = Tc.surface,
        shape = corner,
        title = { Text(title, style = Tc.name) },
        text = { Text(body, style = Tc.mono) },
        confirmButton = { Flat(yes, color = Tc.danger) { go(); close(); m.changed() } },
        dismissButton = { Flat("Cancel", color = Tc.dim, onClick = close) },
    )
}

/** ADR-074: `#general`'s id in hex, and the shared view of former channels. */
internal const val GENERAL_CHANNEL = "00000000000000000000000000000000"
internal const val FORMER_CHANNELS = "former"

/** ADR-074: the group's channels; the main admin creates, renames, moves and deletes them. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun Channels(m: Model, g: GroupView, current: String, open: (String) -> Unit, close: () -> Unit) {
    val a = m.account ?: return
    @Suppress("UNUSED_EXPRESSION") m.version
    val context = androidx.compose.ui.platform.LocalContext.current
    val channels = runCatching { a.groupChannels(g.index) }.getOrDefault(emptyList())
    val active = channels.filterNot { it.former }
    val former = channels.filter { it.former }
    val admin = runCatching { a.canEditGroupChannels(g.index) }.getOrDefault(false)
    var name by remember { mutableStateOf("") }
    var adminsOnly by remember { mutableStateOf(false) }
    var renaming by remember { mutableStateOf<String?>(null) }
    var deleting by remember { mutableStateOf<String?>(null) }
    var ruling by remember { mutableStateOf<String?>(null) }
    val run: (() -> Unit) -> Unit = { go ->
        runCatching(go).onSuccess { m.note = "" }.onFailure { m.note = it.message ?: "$it" }
        m.changed()
    }
    ruling?.let { id ->
        ChannelRules(m, g, id) { ruling = null }
        return
    }
    deleting?.let { id ->
        Confirm(m, "Delete the channel?", "It goes for everyone. Its messages stay readable under Former channels on each device.", "Delete", { deleting = null }) {
            run { a.removeGroupChannel(g.index, id) }
        }
        return
    }
    AlertDialog(
        onDismissRequest = close,
        containerColor = Tc.surface,
        shape = corner,
        title = { Text("Channels", style = Tc.name) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                active.forEachIndexed { n, c ->
                    val mute = when (val until = c.mutedUntil) {
                        null -> "off"
                        ULong.MAX_VALUE -> "always"
                        else -> laterAt(context, until)
                    }
                    val label = "#${c.name}" + if (c.unread > 0u) " · ${c.unread}" else ""
                    Text(
                        label,
                        style = if (c.id == current) Tc.name.copy(color = Tc.lime) else Tc.mono,
                        modifier = Modifier.fillMaxWidth().clickable(onClickLabel = "Open") { open(c.id) }.padding(vertical = 4.dp)
                            .semantics { contentDescription = "$label, mute $mute" },
                    )
                    if (c.adminsOnly) Text("Only admins post", style = Tc.small.copy(color = Tc.dim))
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        Flat("Mute: $mute") { run { a.nextGroupChannelMute(g.index, c.id) } }
                        if (admin) Flat("Rules") { ruling = c.id }
                        if (admin && n > 0) {
                            Flat("Rename") { renaming = c.id; name = c.name; adminsOnly = c.adminsOnly }
                            if (n > 1) Flat("Up") { run { a.moveGroupChannel(g.index, c.id, (n - 2).toUInt()) } }
                            if (n < active.size - 1) Flat("Down") { run { a.moveGroupChannel(g.index, c.id, n.toUInt()) } }
                            Flat("Delete", color = Tc.warn) { deleting = c.id }
                        }
                    }
                }
                if (former.isNotEmpty()) {
                    val unread = former.sumOf { it.unread.toInt() }
                    Text(
                        "Former channels (${former.size})" + if (unread > 0) " · $unread" else "",
                        style = if (current == FORMER_CHANNELS) Tc.name.copy(color = Tc.lime) else Tc.mono,
                        modifier = Modifier.fillMaxWidth().clickable(onClickLabel = "Open") { open(FORMER_CHANNELS) }.padding(vertical = 4.dp),
                    )
                }
                if (admin) {
                    Field(name, { name = it }, if (renaming != null) "New name" else "New channel, e.g. dev")
                    Row(Modifier.fillMaxWidth().clickable { adminsOnly = !adminsOnly }, verticalAlignment = Alignment.CenterVertically) {
                        androidx.compose.material3.Checkbox(checked = adminsOnly, onCheckedChange = { adminsOnly = it })
                        Text("Only admins can post", style = Tc.mono)
                    }
                    Flat(if (renaming != null) "Save" else "Create channel", enabled = name.isNotBlank()) {
                        val id = renaming
                        run {
                            if (id != null) a.renameGroupChannel(g.index, id, name.trim(), adminsOnly) else a.createGroupChannel(g.index, name.trim(), adminsOnly)
                            // Only after it was taken: a refused name keeps the form to fix it.
                            adminsOnly = false
                            renaming = null
                            name = ""
                        }
                    }
                }
            }
        },
        confirmButton = { Flat("Close", onClick = close) },
    )
}
