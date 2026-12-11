package app.termchat

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import app.termchat.engine.Place
import app.termchat.engine.SearchHitView
import app.termchat.engine.age

private val SEARCH_ALL_LIMIT = 50u

/** ADR-071: a local snapshot over the unlocked history; nothing here is persisted. */
@Composable
fun SearchAll(m: Model) {
    val a = m.account ?: return
    var query by remember { mutableStateOf("") }
    // `remember` is the snapshot: account events and recompositions do not rerun it,
    // a changed query does. Leaving the screen drops both the query and the hits.
    val hits = remember(a, query) {
        runCatching { a.searchAll(query, SEARCH_ALL_LIMIT) }.getOrDefault(emptyList())
    }
    val open: (SearchHitView) -> Unit = open@{ hit ->
        val target = runCatching { a.findMessage(hit) }.getOrElse {
            m.note = it.message ?: "$it"
            return@open
        }
        val jump = JumpTarget(hit.key, target.row)
        when (val place = target.place) {
            is Place.Chat -> m.screen = Screen.Chat(place.index, target = jump)
            is Place.Group -> {
                val root = target.threadRoot
                m.screen = when (root) {
                    null -> Screen.Group(place.index, target = jump)
                    else -> Screen.Thread(place.index, root, target = jump)
                }
            }
        }
    }
    Column(Modifier.fillMaxSize()) {
        Row(Modifier.fillMaxWidth().padding(horizontal = 4.dp, vertical = 6.dp), verticalAlignment = Alignment.CenterVertically) {
            IconTap("back", "Back to chats") { m.screen = Screen.Chats }
            Text("Search all chats", style = Tc.name, modifier = Modifier.padding(start = 8.dp))
        }
        Line()
        Field(query, { query = it }, "Messages and document names", Modifier.fillMaxWidth().padding(12.dp))
        if (m.note.isNotEmpty()) Text(m.note, style = Tc.small.copy(color = Tc.warn), modifier = Modifier.padding(horizontal = 12.dp))
        if (query.isNotBlank() && hits.isEmpty()) {
            Text("nothing matches", style = Tc.small.copy(color = Tc.dim), modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp))
        }
        LazyColumn(Modifier.weight(1f).fillMaxWidth()) {
            items(hits) { hit ->
                Column(
                    Modifier.fillMaxWidth()
                        .clickable { open(hit) }
                        .padding(horizontal = 12.dp, vertical = 10.dp),
                ) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text(hit.chatName, style = Tc.mono, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                        Text(age(hit.at), style = Tc.small.copy(color = Tc.dim), modifier = Modifier.padding(start = 8.dp))
                    }
                    val text = hit.author?.let { "$it · ${hit.snippet}" } ?: hit.snippet
                    Text(text, style = Tc.small.copy(color = Tc.dim), maxLines = 2, overflow = TextOverflow.Ellipsis)
                }
                Line()
            }
            if (hits.size == SEARCH_ALL_LIMIT.toInt()) {
                item {
                    Text(
                        "Only the first 50 newest hits are shown",
                        style = Tc.small.copy(color = Tc.warn),
                        modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
                    )
                }
            }
        }
    }
}
