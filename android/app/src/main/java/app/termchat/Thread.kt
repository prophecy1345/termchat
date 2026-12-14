package app.termchat

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.dp
import app.termchat.engine.MessageKey
import app.termchat.engine.Place

/** One group thread (W2): its root at the top, then every answer to it, oldest first. */
@Composable
fun ThreadScreen(m: Model, thread: Screen.Thread) {
    val a = m.account ?: return
    @Suppress("UNUSED_EXPRESSION") m.version
    val msgs = runCatching {
        a.groupThreadMessages(thread.index, thread.root)
    }.getOrDefault(emptyList())
    val back: () -> Unit = {
        m.screen = Screen.Group(thread.index)
    }
    BackHandler(onBack = back)
    if (msgs.isEmpty()) {
        LaunchedEffect(Unit) { back() }
        return
    }
    val channel = runCatching {
        a.groupChannels(thread.index).firstOrNull { it.id == msgs.first().channel }
    }.getOrNull()
    val repliesOnly = channel?.repliesOnly == true
    val context = LocalContext.current
    val fail: (Throwable) -> Unit = { m.note = it.message ?: "$it" }
    val place = Place.Group(thread.index)
    val draftKey = "${thread.index}:${thread.root.id}:${thread.root.at}"
    var text by remember(thread.root) {
        val saved = m.threadDraft.takeIf { m.threadDraftKey == draftKey }.orEmpty()
        mutableStateOf(TextFieldValue(saved, TextRange(saved.length)))
    }
    val updateText: (TextFieldValue) -> Unit = {
        text = it
        m.threadDraftKey = draftKey
        m.threadDraft = it.text
    }
    // An edit of our message, by key: rows move as older ones expire.
    var edit by remember(thread.root) { mutableStateOf<Pair<MessageKey, String>?>(null) }
    var unsend by remember(thread.root) { mutableStateOf<MessageKey?>(null) }
    var moddelete by remember(thread.root) { mutableStateOf<MessageKey?>(null) }
    var forwarding by remember(thread.root) { mutableStateOf<MessageKey?>(null) }
    var reminding by remember(thread.root) { mutableStateOf<ULong?>(null) }
    var voters by remember(thread.root) { mutableStateOf<Pair<String, ULong>?>(null) }
    var changeEvent by remember(thread.root) { mutableStateOf<Triple<String, ULong, app.termchat.engine.EventView>?>(null) }
    val group = a.groups().firstOrNull { it.index == thread.index }
    val gid = group?.id
    val listState = rememberLazyListState()
    // ADR-071/ADR-064: a search, pin or reminder jump marks its answer briefly.
    var jumpMark by remember(thread.root, thread.target) { mutableStateOf(thread.target?.key) }
    var pendingTarget by remember(thread.root, thread.target) { mutableStateOf(thread.target) }
    LaunchedEffect(jumpMark) {
        if (jumpMark != null) {
            kotlinx.coroutines.delay(1200)
            jumpMark = null
        }
    }
    LaunchedEffect(pendingTarget, msgs.size) {
        val wanted = pendingTarget ?: return@LaunchedEffect
        val pos = msgs.indexOfFirst { sameMessageKey(messageKeyOf(it), wanted.key) }
        if (pos >= 0) {
            listState.animateScrollToItem(pos)
            pendingTarget = null
        } else if (msgs.none { sameMessageKey(messageKeyOf(it), wanted.key) }) {
            pendingTarget = null
        }
    }
    Column(Modifier.fillMaxSize()) {
        Row(Modifier.fillMaxWidth().padding(horizontal = 4.dp, vertical = 6.dp), verticalAlignment = Alignment.CenterVertically) {
            IconTap("back", "Back to the chat") { back() }
            Text("Thread · ${msgs.size - 1} repl${if (msgs.size == 2) "y" else "ies"}", style = Tc.name, modifier = Modifier.padding(start = 8.dp))
        }
        Line()
        LazyColumn(
            Modifier.weight(1f).fillMaxWidth().padding(horizontal = 12.dp),
            state = listState,
            verticalArrangement = Arrangement.spacedBy(10.dp),
            contentPadding = PaddingValues(vertical = 12.dp),
        ) {
            items(msgs) { msg ->
                val key = messageKeyOf(msg)
                // In the thread every answer is to its first message: no quote, as on the desktop.
                Bubble(msg.copy(quote = null), true, { what ->
                    when (what) {
                        "edit" -> {
                            edit = key to ""
                            text = TextFieldValue(msg.text, TextRange(msg.text.length))
                        }
                        "delete" -> unsend = key
                        "mod-delete" -> moddelete = key
                        "copy" -> copySensitive(context, msg.text)
                        "forward" -> forwarding = key
                        "remind" -> reminding = msg.id
                        "pin" -> {
                            runCatching { a.pinGroupMessage(thread.index, key) }.onFailure(fail)
                            m.changed()
                        }
                        "unpin" -> {
                            runCatching { a.unpinGroup(thread.index) }.onFailure(fail)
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
                            if (poll != null && id != null && gid != null) {
                                runCatching { a.closePoll(gid, poll.author, id) }.onFailure(fail)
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
                            if (event != null && id != null && gid != null) {
                                runCatching { a.cancelEvent(gid, event.author, id) }.onFailure(fail)
                                m.changed()
                            }
                        }
                        else -> {
                            val choice = what.removePrefix("vote:").toUByteOrNull()
                            val rsvp = what.removePrefix("rsvp:").toUByteOrNull()
                            val remind = what.removePrefix("event-remind:").toULongOrNull()
                            val poll = msg.poll
                            val event = msg.event
                            val id = msg.id
                            if (rsvp != null && what.startsWith("rsvp:") && event != null && id != null) {
                                if (gid != null) runCatching { a.answerEvent(gid, event.author, id, rsvp) }.onFailure(fail)
                            } else if (remind != null && what.startsWith("event-remind:") && event != null && id != null) {
                                if (gid != null) runCatching { a.remindEvent(gid, event.author, id, remind) }.onFailure(fail)
                            } else if (choice != null && what.startsWith("vote:") && poll != null && id != null) {
                                if (gid != null) runCatching { a.togglePollOption(gid, poll.author, id, choice) }.onFailure(fail)
                            } else if (choice != null && !what.startsWith("vote:")) {
                                val tap = if (msg.myReaction == choice) null else choice
                                runCatching { a.reactGroup(thread.index, key, tap) }.onFailure(fail)
                            }
                            m.changed()
                        }
                    }
                }, group = true, canPin = runCatching { a.canPinGroup(thread.index) }.getOrDefault(false), pinned = runCatching { a.groupPinned(thread.index) }.getOrNull()?.key?.let { sameMessageKey(it, key) } == true, marked = jumpMark?.let { sameMessageKey(key, it) } == true, formatted = m.showFormatting, parse = { runCatching { a.parseMarkdownInGroup(thread.index, it) }.getOrNull() }, inThread = true, canEdit = !repliesOnly || msg.inThread) { }
            }
        }
        if (m.note.isNotEmpty()) Text(m.note, style = Tc.small.copy(color = Tc.warn), modifier = Modifier.padding(horizontal = 12.dp))
        edit?.let { (key, _) ->
            Row(Modifier.fillMaxWidth().padding(start = 12.dp, end = 4.dp, top = 6.dp), verticalAlignment = Alignment.CenterVertically) {
                IconText("edit", "Editing your message", Tc.mono, Tc.lime, Modifier.weight(1f))
                IconTap("close", "Cancel") {
                    text = TextFieldValue("")
                    updateText(TextFieldValue(""))
                    edit = null
                }
            }
        }
        // The same formatting and emoji as the group's field, for this field.
        val focus = remember(thread.root) { FocusRequester() }
        var emoji by remember { mutableStateOf(false) }
        if (group?.ownMutedUntil == null) FormatBar(
            runCatching { a.emojiSprite(":smile:")?.rows }.getOrNull(),
            if (emoji) {
                {
                    EmojiPicker(runCatching { a.emojiChoicesInGroup(thread.index) }.getOrDefault(emptyList())) {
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
        group?.ownMutedUntil?.let { end ->
            Row(Modifier.fillMaxWidth().padding(12.dp), verticalAlignment = Alignment.CenterVertically) {
                Text("Muted until ${laterAt(context, end)}", style = Tc.mono.copy(color = Tc.warn))
            }
        }
        if (group?.ownMutedUntil == null) SlowLine(m, channel)
        if (group?.ownMutedUntil == null) Row(Modifier.fillMaxWidth().padding(12.dp), verticalAlignment = Alignment.Bottom, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Field(text, updateText, "Answer in the thread", Modifier.weight(1f).heightIn(min = 48.dp).focusRequester(focus), singleLine = false, maxLines = 6)
            Flat(if (edit != null) "Save" else "Send", enabled = text.text.isNotBlank(), color = Tc.lime, modifier = Modifier.height(48.dp)) {
                runCatching {
                    val ed = edit
                    if (ed != null) {
                        a.editGroupMessage(thread.index, ed.first, text.text)
                    } else {
                        a.replyGroupInThread(thread.index, thread.root, text.text)
                    }
                }.onSuccess {
                    text = TextFieldValue("")
                    edit = null
                    m.threadDraft = ""
                    m.threadDraftKey = ""
                    m.note = ""
                    m.changed()
                }.onFailure(fail)
            }
        }
    }
    changeEvent?.let { (author, id, event) ->
        NewEvent(
            initialStart = eventTimeText(event.startsAt),
            initialMinutes = event.duration?.let { (it / 60u).toString() } ?: "",
            close = { changeEvent = null },
        ) { _, at, duration, _ ->
            if (gid == null) Result.failure(IllegalStateException("this group is gone")) else {
                runCatching { a.changeEvent(gid, author, id, at, duration) }.onSuccess { m.changed() }
            }
        }
    }
    forwarding?.let { at -> ForwardTo(m, place, at) { forwarding = null } }
    reminding?.let { id -> RemindIn(m, place, id) { reminding = null } }
    voters?.let { (author, id) ->
        runCatching { a.groupMessages(thread.index).firstOrNull { it.id == id }?.poll }.getOrNull()?.let { poll ->
            PollVoters(poll) { voters = null }
        }
    }
    unsend?.let { at ->
        AlertDialog(
            onDismissRequest = { unsend = null },
            containerColor = Tc.surface,
            shape = corner,
            title = { Text("Delete the message?", style = Tc.name) },
            text = { Text("It goes for everyone in the group.", style = Tc.mono) },
            confirmButton = {
                Flat("Delete", color = Tc.danger) {
                    runCatching {
                        a.deleteGroupMessage(thread.index, at)
                    }.onFailure(fail)
                    unsend = null
                    m.changed()
                }
            },
            dismissButton = { Flat("Cancel", color = Tc.dim) { unsend = null } },
        )
    }
    moddelete?.let { at ->
        AlertDialog(
            onDismissRequest = { moddelete = null },
            containerColor = Tc.surface,
            shape = corner,
            title = { Text("Delete the message?", style = Tc.name) },
            text = { Text("Apps that accept the removal wipe it and show who removed it. A copy or screenshot someone made stays.", style = Tc.mono) },
            confirmButton = {
                Flat("Delete for everyone", color = Tc.danger) {
                    runCatching { a.moderatorDeleteGroupMessage(thread.index, at) }.onFailure(fail)
                    moddelete = null
                    m.changed()
                }
            },
            dismissButton = { Flat("Cancel", color = Tc.dim) { moddelete = null } },
        )
    }
}
