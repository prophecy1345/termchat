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
import java.time.format.DateTimeFormatter

private val eventFormat: DateTimeFormatter = DateTimeFormatter.ofPattern("yyyy-MM-dd HH:mm")

internal fun eventTimeText(ts: ULong): String =
    Instant.ofEpochSecond(ts.toLong()).atZone(ZoneId.systemDefault()).format(eventFormat)

internal fun parseEventTime(text: String): Result<ULong> = runCatching {
    val at = LocalDateTime.parse(text.trim(), eventFormat).atZone(ZoneId.systemDefault()).toEpochSecond()
    if (at < 0) error("use YYYY-MM-DD HH:MM") else at.toULong()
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

@Composable
internal fun EventChoices(event: EventView, mine: Boolean, picking: Boolean, act: (String) -> Unit) {
    Column(Modifier.widthIn(min = 180.dp).padding(top = 8.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(eventTimeText(event.startsAt) + (event.duration?.let { " · ${it / 60u} min" } ?: ""), style = Tc.mono.copy(color = Tc.lime))
        event.place?.let { Text(it, style = Tc.small) }
        if (event.changed) Text("time changed", style = Tc.small.copy(color = Tc.warn))
        if (event.cancelled) Text("cancelled", style = Tc.small.copy(color = Tc.warn))
        Text("going ${event.going.size} · maybe ${event.maybe.size} · can't go ${event.cantGo.size}", style = Tc.small)
        if (event.going.isNotEmpty()) Text("Going: " + event.going.joinToString { it.name }, style = Tc.small)
        if (event.maybe.isNotEmpty()) Text("Maybe: " + event.maybe.joinToString { it.name }, style = Tc.small)
        if (event.cantGo.isNotEmpty()) Text("Can't go: " + event.cantGo.joinToString { it.name }, style = Tc.small)
        if (event.reminder != null) Text("Reminder set", style = Tc.small.copy(color = Tc.lime))
        if (!picking) {
            Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Flat("Going", color = if (event.ownAnswer == 1.toUByte()) Tc.lime else Tc.dim, enabled = event.active) { act(if (event.ownAnswer == 1.toUByte()) "rsvp:0" else "rsvp:1") }
                Flat("Maybe", color = if (event.ownAnswer == 2.toUByte()) Tc.lime else Tc.dim, enabled = event.active) { act(if (event.ownAnswer == 2.toUByte()) "rsvp:0" else "rsvp:2") }
                Flat("Can't go", color = if (event.ownAnswer == 3.toUByte()) Tc.lime else Tc.dim, enabled = event.active) { act(if (event.ownAnswer == 3.toUByte()) "rsvp:0" else "rsvp:3") }
            }
            if (!event.cancelled) Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Text("Remind me", style = Tc.small, modifier = Modifier.align(androidx.compose.ui.Alignment.CenterVertically))
                // The chosen one stands out, as pressed; pressed again, it goes.
                for ((label, offset) in listOf("At start" to 0uL, "15 min before" to 900uL, "1 hour before" to 3600uL)) {
                    Flat(label, color = if (event.reminder == offset) Tc.lime else Tc.dim) { act("event-remind:$offset") }
                }
            }
            if (mine) Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Flat("Change time", color = Tc.lime) { act("change-event") }
                if (!event.cancelled) Flat("Cancel event", color = Tc.warn) { act("cancel-event") }
            }
        }
    }
}
