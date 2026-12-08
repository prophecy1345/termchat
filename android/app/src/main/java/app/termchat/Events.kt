package app.termchat

import androidx.compose.foundation.border
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import app.termchat.engine.EventView
import java.time.Instant
import java.time.LocalDateTime
import java.time.ZoneId
import java.time.ZoneOffset
import java.time.format.DateTimeFormatter
import java.time.format.ResolverStyle

private val eventFormat: DateTimeFormatter = DateTimeFormatter.ofPattern("yyyy-MM-dd HH:mm")

internal fun eventTimeText(ts: ULong): String =
    Instant.ofEpochSecond(ts.toLong()).atZone(ZoneId.systemDefault()).format(eventFormat)

/** Strict: 2027-02-30 is refused, not moved to the 28th (audit 2026-12-08, finding 2). */
private val eventInput: DateTimeFormatter =
    DateTimeFormatter.ofPattern("uuuu-MM-dd HH:mm").withResolverStyle(ResolverStyle.STRICT)

/** As the engine reads it: local time, or with UTC or an offset such as +02:00 after it. */
internal fun parseEventTime(text: String): Result<ULong> = runCatching {
    val bad = "use YYYY-MM-DD HH:MM"
    val parts = text.trim().split(Regex("\\s+"))
    if (parts.size !in 2..3) error(bad)
    val local = runCatching { LocalDateTime.parse("${parts[0]} ${parts[1]}", eventInput) }.getOrElse { error(bad) }
    val at = if (parts.size == 3) {
        val offset = if (parts[2] == "UTC") ZoneOffset.UTC else runCatching { ZoneOffset.of(parts[2]) }.getOrElse { error("write the offset as +02:00") }
        local.toEpochSecond(offset)
    } else {
        // A time the clocks skip is refused; one they pass twice needs the offset.
        val valid = ZoneId.systemDefault().rules.getValidOffsets(local)
        when (valid.size) {
            0 -> error("that time does not exist here: the clocks skip it")
            1 -> local.toEpochSecond(valid[0])
            else -> error("that time happens twice here: add the offset, as in 02:30 +02:00")
        }
    }
    if (at < 0) error(bad) else at.toULong()
}

@Composable
internal fun NewEvent(
    initialStart: String = "",
    initialMinutes: String = "",
    close: () -> Unit,
    create: (String, ULong, UInt?, String?) -> Result<Unit>,
) {
    var title by remember { mutableStateOf("") }
    var start by remember { mutableStateOf(initialStart) }
    var minutes by remember { mutableStateOf(initialMinutes) }
    var place by remember { mutableStateOf("") }
    var error by remember { mutableStateOf("") }
    AlertDialog(
        onDismissRequest = close,
        title = { Text(if (initialStart.isEmpty()) "New event" else "Change time", style = Tc.name) },
        containerColor = Tc.surface,
        shape = corner,
        text = {
            Column(Modifier.heightIn(max = 400.dp).verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text("Time is local on this device, or marked UTC.", style = Tc.small)
                if (initialStart.isEmpty()) Field(title, { title = it }, "Title", Modifier.fillMaxWidth())
                Field(start, { start = it }, "YYYY-MM-DD HH:MM", Modifier.fillMaxWidth())
                Field(minutes, { minutes = it }, "Duration in minutes, optional", Modifier.fillMaxWidth())
                if (initialStart.isEmpty()) Field(place, { place = it }, "Place, optional", Modifier.fillMaxWidth())
                if (error.isNotEmpty()) Text(error, style = Tc.small.copy(color = Tc.warn))
            }
        },
        confirmButton = {
            Flat(if (initialStart.isEmpty()) "Create event" else "Change time", color = Tc.lime) {
                val at = parseEventTime(start).getOrElse {
                    error = it.message ?: "$it"
                    return@Flat
                }
                val duration = if (minutes.isBlank()) null else minutes.trim().toULongOrNull()?.let {
                    if (it <= 43200uL) (it * 60uL).toUInt() else null
                }
                if (minutes.isNotBlank() && duration == null) {
                    error = "duration is minutes, at most 30 days"
                    return@Flat
                }
                create(title, at, duration, place.trim().ifEmpty { null })
                    .onSuccess { close() }
                    .onFailure { error = it.message ?: "$it" }
            }
        },
        dismissButton = { Flat("Cancel", onClick = close) },
    )
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun EventChoices(event: EventView, mine: Boolean, picking: Boolean, act: (String) -> Unit) {
    Column(Modifier.widthIn(min = 220.dp).padding(top = 4.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Text(eventTimeText(event.startsAt) + (event.duration?.let { " · ${it / 60u} min" } ?: ""), style = Tc.mono.copy(color = Tc.lime))
        event.place?.let { Text(it, style = Tc.mono) }
        if (event.changed) Text("time changed", style = Tc.small.copy(color = Tc.warn))
        if (event.cancelled) Text("cancelled", style = Tc.small.copy(color = Tc.warn))
        Text("going ${event.going.size} · maybe ${event.maybe.size} · can't go ${event.cantGo.size}", style = Tc.small.copy(color = Tc.text), modifier = Modifier.padding(top = 4.dp))
        if (event.going.isNotEmpty()) Text("Going: " + event.going.joinToString { it.name }, style = Tc.small)
        if (event.maybe.isNotEmpty()) Text("Maybe: " + event.maybe.joinToString { it.name }, style = Tc.small)
        if (event.cantGo.isNotEmpty()) Text("Can't go: " + event.cantGo.joinToString { it.name }, style = Tc.small)
        if (picking) return@Column
        val chips = Modifier.padding(top = 4.dp)
        FlowRow(chips, horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            for ((label, answer) in listOf("Going" to 1, "Maybe" to 2, "Can't go" to 3)) {
                val on = event.ownAnswer == answer.toUByte()
                Chip(label, on, event.active) { act(if (on) "rsvp:0" else "rsvp:$answer") }
            }
        }
        if (!event.cancelled) {
            Text("Remind me", style = Tc.small, modifier = Modifier.padding(top = 6.dp))
            FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                // The chosen one stands out, as pressed; pressed again, it goes.
                for ((label, offset) in listOf("At start" to 0uL, "15 min before" to 900uL, "1 hour before" to 3600uL)) {
                    Chip(label, event.reminder == offset) { act("event-remind:$offset") }
                }
            }
        }
        if (mine) {
            Spacer(Modifier.height(2.dp))
            Line()
            FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Flat("Change time", color = Tc.lime) { act("change-event") }
                if (!event.cancelled) Flat("Cancel event", color = Tc.warn) { act("cancel-event") }
            }
        }
    }
}

/** One answer or reminder: outlined, the chosen one in the accent colour. */
@Composable
private fun Chip(label: String, on: Boolean, enabled: Boolean = true, onClick: () -> Unit) {
    val color = when {
        !enabled -> Tc.dim
        on -> Tc.lime
        else -> Tc.text
    }
    Box(
        Modifier.border(1.dp, if (on) Tc.lime else Tc.line, corner)
            .selectable(on, enabled = enabled, role = Role.Button, onClick = onClick)
            .padding(horizontal = 12.dp, vertical = 8.dp),
    ) { Text(label, style = Tc.small.copy(color = color)) }
}
