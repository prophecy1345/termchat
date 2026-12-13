package app.termchat

import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.InterceptPlatformTextInput
import androidx.compose.ui.platform.PlatformTextInputMethodRequest

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.foundation.Canvas
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import app.termchat.engine.icons
import app.termchat.engine.PinView
import app.termchat.engine.MarkdownBlock
import app.termchat.engine.parseMarkdown
import app.termchat.engine.contactIcons
import app.termchat.engine.ContactIconDrawing
import app.termchat.engine.Place
import app.termchat.engine.laterChoices
import app.termchat.engine.shortSpan
import androidx.compose.ui.graphics.StrokeJoin

val corner = RoundedCornerShape(6.dp)

/** Every field below asks the keyboard not to learn what is typed (ADR-011). */
@OptIn(ExperimentalComposeUiApi::class)
@Composable
fun NoLearning(content: @Composable () -> Unit) = InterceptPlatformTextInput(
    interceptor = { request, next ->
        next.startInputMethod(object : PlatformTextInputMethodRequest {
            override fun createInputConnection(outAttributes: EditorInfo): InputConnection {
                val connection = request.createInputConnection(outAttributes)
                outAttributes.imeOptions = outAttributes.imeOptions or EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING
                return connection
            }
        })
    },
    content = content,
)

/** Square initials, like the reference's avatars, or the icon chosen for the chat. */
@Composable
fun Avatar(name: String, size: Dp = 42.dp, icon: String? = null) {
    if (icon != null && icon in CONTACT_ICONS) {
        Box(Modifier.size(size).background(Tc.surface, RoundedCornerShape(4.dp)), contentAlignment = Alignment.Center) {
            ContactGlyph(icon, Tc.text, size * 0.45f)
        }
        return
    }
    // Only the name: after "·" comes the start of the fingerprint (ADR-007).
    val initials = name.substringBefore('·').split(' ').filter { it.isNotBlank() }.take(2)
        .joinToString("") { it.first().uppercase() }.ifEmpty { "?" }
    Box(
        Modifier.size(size).background(Tc.surface, RoundedCornerShape(4.dp)),
        contentAlignment = Alignment.Center,
    ) { Text(initials, style = Tc.small.copy(color = Tc.text)) }
}

/** A bordered monospace field. Never learns what is typed (ADR-011). */
@Composable
fun Field(
    value: String,
    onChange: (String) -> Unit,
    hint: String,
    modifier: Modifier = Modifier,
    secret: Boolean = false,
    singleLine: Boolean = true,
    // Taller text scrolls inside the field instead of pushing the screen away.
    maxLines: Int = 8,
) {
    // Text put in from outside (an edit, a clear) gets the cursor at its end.
    var field by remember { mutableStateOf(TextFieldValue(value, TextRange(value.length))) }
    if (field.text != value) field = TextFieldValue(value, TextRange(value.length))
    Field(
        field,
        {
            field = it
            if (it.text != value) onChange(it.text)
        },
        hint, modifier, secret, singleLine, maxLines,
    )
}

@Composable
internal fun Field(
    value: TextFieldValue,
    onChange: (TextFieldValue) -> Unit,
    hint: String,
    modifier: Modifier = Modifier,
    secret: Boolean = false,
    singleLine: Boolean = true,
    maxLines: Int = 8,
) {
    BasicTextField(
        value = value,
        onValueChange = onChange,
        singleLine = singleLine,
        maxLines = if (singleLine) 1 else maxLines,
        textStyle = Tc.mono,
        cursorBrush = SolidColor(Tc.lime),
        visualTransformation = if (secret) PasswordVisualTransformation() else VisualTransformation.None,
        keyboardOptions = KeyboardOptions(
            autoCorrectEnabled = false,
            keyboardType = if (secret) KeyboardType.Password else KeyboardType.Text,
        ),
        modifier = modifier.border(1.dp, Tc.line, corner).padding(horizontal = 14.dp, vertical = 13.dp),
        decorationBox = { inner ->
            Box(contentAlignment = Alignment.CenterStart) {
                if (value.text.isEmpty()) Text(hint, style = Tc.mono.copy(color = Tc.dim))
                inner()
            }
        },
    )
}

/** PLAN Q4: how much later a message can go, from the engine. */
internal val LATER = laterChoices().map { it.toLong() }

/** "10m", "3h", "1d", from the engine. */
internal fun laterSpan(s: Long) = shortSpan(s.toULong())

/** When a message waiting for later goes: the local time, with the day if not today. */
internal fun laterAt(context: android.content.Context, at: ULong): String {
    val ms = at.toLong() * 1000
    val sameDay = android.text.format.DateUtils.isToday(ms)
    val flags = android.text.format.DateUtils.FORMAT_SHOW_TIME or if (sameDay) 0 else android.text.format.DateUtils.FORMAT_SHOW_DATE
    // A real context: the 12/24-hour setting is read from it (null crashed the app).
    return android.text.format.DateUtils.formatDateTime(context, ms, flags)
}

/** PLAN Q4: when the typed text goes; [pick] gets the Unix seconds. */
@Composable
internal fun LaterMenu(open: Boolean, close: () -> Unit, pick: (ULong) -> Unit) {
    androidx.compose.material3.DropdownMenu(open, close, containerColor = Tc.surface) {
        LATER.forEach { s ->
            androidx.compose.material3.DropdownMenuItem({ Text("Send in ${laterSpan(s)}", style = Tc.mono) }, {
                close()
                pick((System.currentTimeMillis() / 1000 + s).toULong())
            })
        }
    }
}

/** PLAN Q4: the messages waiting to go later and the reminders, each with a cross. */
@Composable
internal fun LaterStrip(
    items: List<app.termchat.engine.LaterView>,
    cancel: (UInt, app.termchat.engine.LaterView) -> Unit,
    show: (app.termchat.engine.LaterView) -> Unit,
) {
    // What waits here: one button, the list in its own window, so many
    // reminders never crowd the input.
    if (items.isEmpty()) return
    val context = androidx.compose.ui.platform.LocalContext.current
    var open by remember { mutableStateOf(false) }
    Row(Modifier.fillMaxWidth().padding(start = 12.dp, end = 4.dp, top = 4.dp)) {
        Flat("Reminders (${items.size})", color = if (items.any { it.rung }) Tc.lime else Tc.dim) { open = true }
    }
    if (!open) return
    androidx.compose.material3.AlertDialog(
        onDismissRequest = { open = false },
        title = { Text("Reminders", style = Tc.name) },
        containerColor = Tc.surface,
        shape = corner,
        text = {
            Column(
                Modifier.heightIn(max = 420.dp).verticalScroll(androidx.compose.foundation.rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                items.forEachIndexed { n, l ->
                    val label = when {
                        l.rung -> "Reminder"
                        l.remind -> "Remind ${laterAt(context, l.at)}"
                        // Past due and still here: held, as for a removed channel (ADR-074).
                        l.at.toLong() * 1000 <= System.currentTimeMillis() -> "Due, not sent"
                        else -> "Later ${laterAt(context, l.at)}"
                    }
                    Text("$label · ${l.text.lineSequence().first()}", style = Tc.small, maxLines = 2,
                        overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis)
                    Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        if (l.message != null) Flat("Show") { open = false; show(l) }
                        Flat(if (l.rung) "Done" else "Cancel", color = Tc.dim) { cancel(n.toUInt(), l) }
                    }
                }
            }
        },
        confirmButton = { Flat("Close", color = Tc.dim) { open = false } },
    )
}

/** A flat capitals button, like SEND. */
@Composable
fun Flat(label: String, enabled: Boolean = true, color: Color = Tc.lime, modifier: Modifier = Modifier, onLong: (() -> Unit)? = null, onClick: () -> Unit) {
    Box(
        modifier
            .background(Tc.send, corner)
            .combinedClickable(enabled = enabled, onLongClick = onLong, onClick = onClick)
            .padding(horizontal = 18.dp, vertical = 13.dp),
        contentAlignment = Alignment.Center,
    ) { Text(label.uppercase(), style = Tc.caps.copy(color = if (enabled) color else Tc.dim)) }
}

@Composable
fun Line() = HorizontalDivider(color = Tc.line, thickness = 1.dp)


internal fun aiNotice(baseUrl: String): Pair<String, String> {
    val first = "AI, not a person. No end-to-end encryption to the AI."
    val local = baseUrl.startsWith("http://127.0.0.1") || baseUrl.startsWith("http://localhost") || baseUrl.startsWith("http://[::1]")
    val second = if (local) {
        "What you send here goes to the model server on this device at $baseUrl. Check that the address really is local."
    } else {
        val provider = when (baseUrl) {
            "https://openrouter.ai/api/v1" -> "OpenRouter"
            "https://generativelanguage.googleapis.com/v1beta/openai" -> "Gemini"
            "http://127.0.0.1:11434/v1" -> "Ollama"
            else -> "the chosen provider"
        }
        "What you send here goes to $provider at $baseUrl."
    }
    return first to second
}

/** A row in a menu or the settings list. */
@Composable
fun MenuRow(label: String, detail: String = "", color: Color = Tc.text, dot: Boolean = false, onClick: () -> Unit) {
    Column(Modifier.fillMaxWidth().clickable(onClick = onClick).padding(horizontal = 16.dp, vertical = 14.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Text(label, style = Tc.mono.copy(color = color))
            if (dot) PixelIcon("dot", Tc.lime, 12.dp)
        }
        if (detail.isNotEmpty()) Text(detail, style = Tc.small)
    }
}

/** The shared icons (engine icons.rs): one-pixel line art in an 11×11 square. */
/** ADR-064: the pinned message as a row over the list; a tap jumps to it, a long press opens its menu. */
@Composable
internal fun PinBar(pin: PinView, parse: (String) -> List<MarkdownBlock>? = { parseMarkdown(it) }, onLongPress: () -> Unit = {}, onTap: () -> Unit) {
    Row(
        Modifier.fillMaxWidth()
            .pointerInput(pin.key) { detectTapGestures(onTap = { onTap() }, onLongPress = { onLongPress() }) }
            .padding(horizontal = 12.dp, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        PixelIcon("pin", Tc.lime)
        val first = pin.text.lineSequence().first().take(80)
        MarkdownText(if (first.length < pin.text.lineSequence().first().length) "$first…" else first, quote = true, links = false, parse = parse)
    }
}

internal val ICONS: Map<String, ByteArray> = icons().associate { it.name to it.pixels }

/** Icon `name` in `color`; its pixels are whole screen pixels, so lines stay fine and sharp. */
@Composable
internal fun PixelIcon(name: String, color: Color, size: Dp = 14.dp, modifier: Modifier = Modifier) {
    val p = ICONS[name] ?: return
    Canvas(modifier.size(size)) {
        val px = kotlin.math.floor(this.size.width / 11f).coerceAtLeast(1f)
        val off = kotlin.math.floor((this.size.width - px * 11f) / 2f)
        for (k in 0 until p.size / 2) {
            drawRect(color, Offset(off + p[2 * k].toInt() * px, off + p[2 * k + 1].toInt() * px), Size(px, px))
        }
    }
}

/** Contact icons (engine contact_icons.rs): our own line drawings on a 24×24 grid. */
internal val CONTACT_ICONS: Map<String, ContactIconDrawing> = contactIcons().associateBy { it.name }

/** ADR-067: the same drawings in their wire-stable order (engine `contact_icons::ALL`). */
internal val CONTACT_ICONS_LIST: List<ContactIconDrawing> = contactIcons()

/** Contact icon `name` in `color`, stroked with round caps. */
@Composable
internal fun ContactGlyph(name: String, color: Color, size: Dp) {
    val d = CONTACT_ICONS[name] ?: return
    Canvas(Modifier.size(size)) {
        val k = this.size.width / 24f
        val stroke = Stroke(width = 1.75f * k, cap = StrokeCap.Round, join = StrokeJoin.Round)
        d.lines.forEach { l ->
            val path = Path()
            for (i in 0 until l.size / 2) {
                if (i == 0) path.moveTo(l[0] * k, l[1] * k) else path.lineTo(l[2 * i] * k, l[2 * i + 1] * k)
            }
            drawPath(path, color, style = stroke)
        }
        for (i in 0 until d.dots.size / 2) drawCircle(color, 1.1f * k, Offset(d.dots[2 * i] * k, d.dots[2 * i + 1] * k))
    }
}

/** The local icon of a chat or group, in place of its letter: only on this device. */
@Composable
internal fun IconPicker(m: Model) {
    val a = m.account ?: return
    val place = m.picking ?: return
    val now = when (place) {
        is Place.Chat -> a.contacts().firstOrNull { it.index == place.index }?.icon
        is Place.Group -> a.groups().firstOrNull { it.index == place.index }?.icon
    }
    val pick = { icon: String? ->
        runCatching {
            when (place) {
                is Place.Chat -> a.setIcon(place.index, icon)
                is Place.Group -> a.setGroupIcon(place.index, icon)
            }
        }.onFailure { m.note = it.message ?: "$it" }
        m.picking = null
        m.changed()
    }
    androidx.compose.material3.AlertDialog(
        onDismissRequest = { m.picking = null },
        containerColor = Tc.surface,
        shape = corner,
        title = { Text("Icon", style = Tc.name) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text("Only on this device: they never see it.", style = Tc.small)
                CONTACT_ICONS.keys.chunked(5).forEach { row ->
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        row.forEach { name ->
                            Box(
                                Modifier.size(44.dp)
                                    .background(Tc.bg, RoundedCornerShape(4.dp))
                                    .border(1.dp, if (name == now) Tc.lime else Tc.line, RoundedCornerShape(4.dp))
                                    .semantics { contentDescription = name }
                                    .clickable { pick(name) },
                                contentAlignment = Alignment.Center,
                            ) { ContactGlyph(name, Tc.text, 20.dp) }
                        }
                    }
                }
            }
        },
        confirmButton = { Flat("Letter", color = if (now == null) Tc.lime else Tc.text) { pick(null) } },
        dismissButton = { Flat("Cancel", color = Tc.dim) { m.picking = null } },
    )
}

/** An icon that is a button, named for TalkBack. */
@Composable
internal fun IconTap(name: String, hint: String, color: Color = Tc.text, onClick: () -> Unit) {
    Box(Modifier.semantics { contentDescription = hint }.clickable(onClick = onClick).padding(10.dp)) {
        PixelIcon(name, color, 16.dp)
    }
}

/** An icon, then a line of text. */
@Composable
internal fun IconText(name: String, text: String, style: TextStyle, color: Color, modifier: Modifier = Modifier, size: Dp = 14.dp) {
    Row(modifier, verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        PixelIcon(name, color, size)
        Text(text, style = style.copy(color = color), maxLines = 1, overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis)
    }
}

/** A dropdown entry, with a dot when something waits behind it. */
@Composable
internal fun MenuItem(label: String, dot: Boolean = false, go: () -> Unit) {
    DropdownMenuItem(
        { Text(label, style = Tc.mono) }, go,
        trailingIcon = if (dot) ({ PixelIcon("dot", Tc.lime, 12.dp) }) else null,
    )
}

/** A chat's timer: "off", or as the engine writes it. */
fun span(seconds: UInt?): String = seconds?.let { shortSpan(it.toULong()) } ?: "off"

val TextStyle.dim get() = copy(color = Tc.dim)

/** The attach button's icon: a paperclip drawn in the theme's line, like the
 *  timer's envelope, instead of the system's coloured emoji. */
@Composable
fun Paperclip(color: Color) {
    Box(Modifier.size(width = 14.dp, height = 22.dp).drawBehind {
        val u = size.width / 14f
        fun arc(cx: Float, cy: Float, r: Float, start: Float) =
            Rect(cx * u - r * u, cy * u - r * u, cx * u + r * u, cy * u + r * u) to start
        val clip = Path().apply {
            moveTo(5f * u, 8f * u)
            lineTo(5f * u, 16f * u)
            arc(7.5f, 16f, 2.5f, 180f).let { (r, a) -> arcTo(r, a, -180f, false) }
            lineTo(10f * u, 5f * u)
            arc(6.5f, 5f, 3.5f, 0f).let { (r, a) -> arcTo(r, a, -180f, false) }
            lineTo(3f * u, 17f * u)
            arc(7.5f, 17f, 4.5f, 180f).let { (r, a) -> arcTo(r, a, -180f, false) }
            lineTo(12f * u, 9f * u)
        }
        drawPath(clip, color, style = Stroke(width = 1.5.dp.toPx(), cap = StrokeCap.Round))
    })
}

/** A menu item that leaves its menu open: for a choice tapped through, as Mute's spans. */
@androidx.compose.runtime.Composable
internal fun KeepOpen(label: String, go: () -> Unit) {
    androidx.compose.material3.DropdownMenuItem({ androidx.compose.material3.Text(label, style = Tc.mono) }, go)
}
