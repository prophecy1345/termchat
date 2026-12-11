package app.termchat

import android.content.Intent
import android.content.pm.ApplicationInfo
import android.os.Bundle
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.*
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.compose.ui.input.pointer.pointerInput
import androidx.lifecycle.lifecycleScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

class MainActivity : ComponentActivity() {
    private lateinit var model: Model

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        // No screenshots, no preview in the recent apps list (ADR-011). Debug
        // builds, never shipped, allow them so the UI can be checked.
        if (applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE == 0) {
            window.setFlags(WindowManager.LayoutParams.FLAG_SECURE, WindowManager.LayoutParams.FLAG_SECURE)
        }
        model = (application as TermchatApp).model
        takeShare(intent)
        setContent { TermchatTheme { NoLearning { Surface(Modifier.fillMaxSize()) { Root(model) } } } }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        takeShare(intent)
    }

    /** Text or one file from another app's share sheet; nothing is sent until a chat is picked. */
    private fun takeShare(intent: Intent?) {
        if (intent?.action != Intent.ACTION_SEND) return
        val text = intent.getStringExtra(Intent.EXTRA_TEXT)?.takeIf { it.isNotBlank() }
        @Suppress("DEPRECATION")
        val uri = intent.getParcelableExtra<android.net.Uri>(Intent.EXTRA_STREAM)
        // Handled once: a rotation must not bring the same share back.
        intent.action = null
        // Audit G7: the latest share wins, in any activity of the app; a
        // slower earlier one is dropped (`shareSeq` lives in the shared model).
        val seq = ++model.shareSeq
        if (uri == null) {
            model.share = text?.let { Share(it, null, null) }
            model.note = ""
            return
        }
        // The earlier choice goes at once: a failed import never leaves it
        // there to send (audit 2026-11-30e, 4).
        model.share = null
        model.note = "reading the shared file…"
        // Audit 2026-11-30 F8: a cloud provider may take long; not on the main thread.
        lifecycleScope.launch {
            val read = withContext(Dispatchers.IO) { runCatching { readDocument(this@MainActivity, uri) } }
            if (seq != model.shareSeq) return@launch
            read.onSuccess { (name, bytes) -> model.share = Share(null, name, bytes); model.note = "" }
                .onFailure { model.note = it.message ?: "this file cannot be shared" }
        }
    }

    override fun onStop() {
        super.onStop()
        model.visible = false
        model.armLock()
    }

    override fun onStart() {
        super.onStart()
        LockAlarm.disarm(this)
        // Before anything shows or a touch can reset the time: the periodic
        // check stops while the phone sleeps. Stay connected: time in the
        // background does not count (ADR-012); otherwise it does (ADR-011).
        if (model.stay) model.touch() else model.lockIfIdle()
        model.visible = true
        model.account?.reconnect()
        model.seen()
    }
}

@Composable
private fun Root(m: Model) {
    BackHandler(enabled = m.screen != Screen.Chats && m.screen != Screen.Start) { m.screen = Screen.Chats }
    Box(
        Modifier.fillMaxSize().safeDrawingPadding().imePadding().pointerInput(Unit) {
            awaitPointerEventScope { while (true) { awaitPointerEvent(); m.touch() } }
        },
    ) {
        when (val s = m.screen) {
            Screen.Start -> Start(m)
            Screen.Chats -> Chats(m)
            Screen.Search -> SearchAll(m)
            is Screen.Chat -> Chat(m, s.index, s.ask, s.target)
            is Screen.Group -> Group(m, s.index, s.target)
            is Screen.Thread -> ThreadScreen(m, s)
            Screen.Invite -> Invite(m)
            Screen.Add -> Add(m)
            is Screen.Settings -> Settings(m, s.tab)
            Screen.News -> News(m)
            Screen.Bridges -> Bridges(m)
            Screen.Devices -> Devices(m)
            Screen.LinkCode -> LinkCode(m)
        }
    }
    // Shared from another app: pick where it goes once the identity is open.
    if (m.share != null && m.account != null && m.screen != Screen.Start) ShareTo(m)
    if (m.picking != null && m.account != null) IconPicker(m)
    // A note belongs to the screen it was said on: leaving it ends the note,
    // so one from a chat does not linger over the list.
    var noteScreen by remember { mutableStateOf(m.screen) }
    if (noteScreen != m.screen) {
        noteScreen = m.screen
        m.note = ""
    }
    // A note is news, not a state: it goes after a while.
    LaunchedEffect(m.note) {
        if (m.note.isNotEmpty()) {
            delay(6000)
            m.note = ""
        }
    }
    // ADR-028: a device waiting for the fingerprint check asks over any screen.
    @Suppress("UNUSED_EXPRESSION") m.version
    m.account?.let { a ->
        a.pendingLink()?.let { i ->
            AlertDialog(
                onDismissRequest = {},
                containerColor = Tc.surface,
                shape = corner,
                title = { Text("Link a device", style = Tc.name) },
                text = {
                    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                        if (a.linkWaiting(i)) {
                            // Our answer is still on its way: the other screen has nothing to compare yet.
                            Text("Reaching the new device… Its screen shows the fingerprint in a moment (through Tor this takes up to half a minute). Then compare.", style = Tc.mono)
                        } else {
                            Text("Both screens show this fingerprint. Go on only if they are the same: someone who copied the link code would show another one.", style = Tc.mono)
                            Text(a.linkFingerprint(), style = Tc.name.copy(color = Tc.lime))
                        }
                    }
                },
                confirmButton = { Flat("The same", enabled = !a.linkWaiting(i)) { a.confirmLink(i); m.note = "confirmed: linking finishes when the other screen agrees"; m.changed() } },
                dismissButton = { Flat("Cancel", color = Tc.dim) { a.cancelLink(i); m.note = "linking cancelled"; m.changed() } },
            )
        }
    }
    m.notice?.let { Dialog(it, "OK") { m.notice = null } }
    m.wipeAnyway?.let {
        AlertDialog(
            onDismissRequest = { m.wipeAnyway = null },
            containerColor = Tc.surface,
        shape = corner,
            title = { Text("Wipe without telling your contacts?", style = Tc.name) },
            text = { Text(it, style = Tc.mono) },
            confirmButton = { Flat("Wipe anyway", color = Tc.danger) { m.wipeAnyway = null; m.account?.wipeNow() } },
            dismissButton = { Flat("Cancel", color = Tc.dim) { m.wipeAnyway = null } },
        )
    }
    if (m.leaving) Dialog("Telling your contacts and the relay…", null) {}
}

@Composable
private fun Dialog(text: String, ok: String?, close: () -> Unit) = AlertDialog(
    onDismissRequest = { if (ok != null) close() },
    containerColor = Tc.surface,
        shape = corner,
    text = { Text(text, style = Tc.mono) },
    confirmButton = { if (ok != null) Flat(ok, onClick = close) },
)
