package app.termchat

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import app.termchat.engine.PollView

@Composable
internal fun NewPoll(close: () -> Unit, create: (String, List<String>, Boolean) -> Result<Unit>) {
    var question by remember { mutableStateOf("") }
    val options = remember { mutableStateListOf("", "") }
    var multi by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf("") }
    AlertDialog(
        onDismissRequest = close,
        title = { Text("New poll", style = Tc.name) },
        containerColor = Tc.surface,
        shape = corner,
        text = {
            Column(Modifier.heightIn(max = 400.dp).verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text("Group members can see who voted.", style = Tc.small)
                Field(question, { question = it }, "Question", Modifier.fillMaxWidth())
                options.forEachIndexed { i, option ->
                    Field(option, { options[i] = it }, "Option ${i + 1}", Modifier.fillMaxWidth())
                }
                if (options.size < 10) Flat("Add option") { options.add("") }
                Row(
                    Modifier.fillMaxWidth().heightIn(min = 48.dp).toggleable(multi, role = Role.Checkbox) { multi = it },
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Box(Modifier.size(20.dp).border(1.dp, Tc.lime, corner), contentAlignment = Alignment.Center) {
                        if (multi) PixelIcon("check", Tc.lime, 14.dp)
                    }
                    Text("Multiple answers", style = Tc.mono)
                }
                if (error.isNotEmpty()) Text(error, style = Tc.small.copy(color = Tc.warn))
            }
        },
        confirmButton = {
            Flat("Create poll", color = Tc.lime) {
                create(question, options.map { it.trim() }.filter { it.isNotEmpty() }, multi)
                    .onSuccess { close() }
                    .onFailure { error = it.message ?: "$it" }
            }
        },
        dismissButton = { Flat("Cancel", onClick = close) },
    )
}

@Composable
internal fun PollChoices(poll: PollView, mine: Boolean, picking: Boolean, act: (String) -> Unit) {
    Column(Modifier.widthIn(min = 180.dp).padding(top = 8.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        poll.options.forEachIndexed { index, option ->
            val color = if (option.selected) Tc.lime else Tc.dim
            val share = (option.voters.size.toFloat() / poll.voters.toFloat().coerceAtLeast(1f)).coerceIn(0f, 1f)
            Column(
                Modifier.fillMaxWidth().border(1.dp, color, corner)
                    .selectable(option.selected, enabled = poll.active && !picking, role = Role.Button) { act("vote:$index") }
                    .padding(vertical = 8.dp, horizontal = 10.dp),
            ) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(option.text, style = Tc.mono, modifier = Modifier.weight(1f))
                    Text("  ${option.voters.size}", style = Tc.small.copy(color = color))
                }
                if (option.selected) Text("Selected", style = Tc.small.copy(color = color))
                Box(Modifier.fillMaxWidth().padding(top = 4.dp).height(4.dp).background(Tc.line, corner)) {
                    Box(Modifier.fillMaxWidth(share).fillMaxHeight().background(Tc.lime, corner))
                }
            }
        }
        Text("${poll.voters} voted" + if (poll.closed) " · closed" else "", style = Tc.small)
        if (!picking) Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            Flat("Voters") { act("voters") }
            if (mine && poll.active) Flat("Close poll", color = Tc.lime) { act("close-poll") }
        }
    }
}

@Composable
internal fun PollVoters(poll: PollView?, close: () -> Unit) {
    AlertDialog(
        onDismissRequest = close,
        title = { Text("Voters", style = Tc.name) },
        containerColor = Tc.surface,
        shape = corner,
        text = {
            Column(Modifier.heightIn(max = 380.dp).verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                if (poll == null) Text("This poll is gone.", style = Tc.mono)
                // Each option beside its voters, names in their chat colours.
                poll?.options?.forEach { option ->
                    Row(Modifier.fillMaxWidth().padding(top = 6.dp)) {
                        Text(
                            "${option.text}  ${option.voters.size}",
                            style = Tc.mono.copy(color = Tc.lime),
                            modifier = Modifier.weight(1f),
                        )
                        Column(Modifier.weight(1f)) {
                            if (option.voters.isEmpty()) Text("no votes", style = Tc.small.copy(color = Tc.dim))
                            option.voters.forEachIndexed { i, name ->
                                val slot = option.slots.getOrNull(i)?.toInt() ?: 11
                                Text(name, style = Tc.small.copy(color = Tc.slots.getOrNull(slot) ?: Tc.lime))
                            }
                        }
                    }
                }
            }
        },
        confirmButton = { Flat("Close", onClick = close) },
    )
}
