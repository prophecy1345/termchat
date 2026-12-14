package app.termchat

import androidx.compose.ui.graphics.Color
import androidx.compose.runtime.mutableLongStateOf
import android.os.SystemClock
import android.widget.Toast
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.InlineTextContent
import androidx.compose.foundation.text.appendInlineContent
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.Placeholder
import androidx.compose.ui.text.PlaceholderVerticalAlign
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.withLink
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import app.termchat.engine.emojiTabLabel
import androidx.compose.ui.Alignment
import androidx.compose.runtime.setValue
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.foundation.layout.width
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.IntRect
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.window.PopupProperties
import androidx.compose.ui.window.PopupPositionProvider
import androidx.compose.ui.window.Popup
import androidx.compose.ui.unit.sp
import app.termchat.engine.EmojiChoiceView
import app.termchat.engine.DiffLine
import app.termchat.engine.MarkdownBlock
import app.termchat.engine.MarkdownSpan
import app.termchat.engine.applyMark
import app.termchat.engine.parseMarkdown

internal enum class Mark(val icon: String, val label: String) {
    Bold("bold", "Bold"), Italic("italic", "Italic"), Strike("strike", "Strikethrough"),
    Code("code", "Inline code"), CodeBlock("code_block", "Code block"), Link("link", "Link"),
    Quote("quote", "Quote"), List("list", "List");

    /** The engine applies it, as in the other apps (ADR-048). */
    fun insert(field: TextFieldValue): TextFieldValue {
        val edit = applyMark(field.text, field.selection.start.toUInt(), field.selection.end.toUInt(), icon)
        return TextFieldValue(edit.text, TextRange(edit.cursor.toInt()))
    }
}

@Composable
internal fun FormatBar(smile: List<String>? = null, picker: (@Composable () -> Unit)? = null, emoji: () -> Unit = {}, close: () -> Unit = {}, apply: (Mark) -> Unit) {
    // A tap outside closes the picker before the smile's own click lands: that click must not reopen it.
    var closedAt by remember { mutableLongStateOf(0L) }
    Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp).horizontalScroll(rememberScrollState())) {
        Mark.entries.forEach { mark ->
            IconTap(mark.icon, mark.label, color = Tc.lime) { apply(mark) }
        }
        // ADR-061: the picker, drawn with the built-in smile, floats above it.
        if (smile != null) Box(Modifier.semantics { contentDescription = "Emoji" }.clickable { if (SystemClock.uptimeMillis() - closedAt > 300) emoji() }.padding(10.dp)) {
            EmojiGrid(smile, Modifier.size(16.dp), tint = Tc.lime)
            if (picker != null) Popup(
                popupPositionProvider = AboveAnchor,
                onDismissRequest = { closedAt = SystemClock.uptimeMillis(); close() },
                properties = PopupProperties(focusable = false, dismissOnClickOutside = true),
            ) { picker() }
        }
    }
}

/** Over its anchor, right edges together, inside the window. */
private object AboveAnchor : PopupPositionProvider {
    override fun calculatePosition(anchorBounds: IntRect, windowSize: IntSize, layoutDirection: LayoutDirection, popupContentSize: IntSize) =
        IntOffset(
            (anchorBounds.right - popupContentSize.width).coerceIn(0, (windowSize.width - popupContentSize.width).coerceAtLeast(0)),
            (anchorBounds.top - popupContentSize.height).coerceAtLeast(0),
        )
}

internal fun insertEmojiReference(text: TextFieldValue, reference: String): TextFieldValue {
    val start = text.selection.min
    val end = text.selection.max
    val merged = text.text.replaceRange(start, end, reference)
    return TextFieldValue(merged, TextRange(start + reference.length))
}

/** Not focusable: the chat and its field stay usable while it is open. */
@Composable
internal fun EmojiPicker(choices: List<EmojiChoiceView>, pick: (String) -> Unit) {
    Column(
        Modifier.width(246.dp).heightIn(max = 246.dp).background(Tc.surface, corner).border(1.dp, Tc.line, corner)
            .verticalScroll(rememberScrollState()).padding(8.dp),
    ) {
        // ADR-061: built-in, then one tab per pack; the label has a fixed width.
        // ADR-069: the group's own pack is a tab of its own, even beside ours of the same name.
        val tabs = choices.map { it.pack to it.group }.distinct()
        var tab by remember { mutableStateOf(0) }
        val shown = tabs.getOrNull(tab)
        if (tabs.size > 1) Row(Modifier.horizontalScroll(rememberScrollState()).padding(bottom = 6.dp), horizontalArrangement = Arrangement.spacedBy(4.dp)) {
            tabs.forEachIndexed { n, (pack, group) ->
                Box(
                    Modifier.width(72.dp).border(1.dp, if (n == tab) Tc.lime else Tc.line, corner)
                        .semantics { contentDescription = if (group) "Group pack ${pack ?: ""}" else pack ?: "built-in" }
                        .clickable { tab = n }.padding(vertical = 6.dp),
                    contentAlignment = Alignment.Center,
                ) { Text(if (group) "G·" + emojiTabLabel(pack).take(6) else emojiTabLabel(pack), style = Tc.small, color = if (n == tab) Tc.lime else Tc.dim, maxLines = 1) }
            }
        }
        for (row in choices.filter { (it.pack to it.group) == shown }.chunked(5)) {
            Row(horizontalArrangement = Arrangement.spacedBy(4.dp), modifier = Modifier.padding(bottom = 4.dp)) {
                for (choice in row) {
                    Box(
                        Modifier.size(42.dp).border(1.dp, if (choice.shadowed) Tc.line else Tc.surface, corner)
                            .semantics { contentDescription = choice.reference }
                            .clickable { pick(choice.reference) }.padding(7.dp),
                    ) { EmojiGrid(choice.rows, Modifier.fillMaxSize()) }
                }
            }
        }
    }
}

@Composable
internal fun EmojiGrid(rows: List<String>, modifier: Modifier = Modifier, tint: Color? = null) {
    Canvas(modifier) {
        val width = rows.firstOrNull()?.length ?: 1
        val height = rows.size.coerceAtLeast(1)
        val px = minOf(size.width / width, size.height / height)
        rows.forEachIndexed { y, row ->
            row.forEachIndexed { x, cell ->
                if (cell != '.') {
                    val slot = when (cell) {
                        '1' -> 9
                        '2' -> 0
                        '3' -> 13
                        '4' -> 14
                        else -> return@forEachIndexed
                    }
                    drawRect(
                        tint ?: Tc.slots.getOrNull(slot) ?: Tc.text,
                        Offset(x * px, y * px),
                        Size(px, px),
                    )
                }
            }
        }
    }
}

/** Only the Rust engine interprets source text. Link clicks always copy plain text. */
@Composable
internal fun MarkdownText(text: String, quote: Boolean = false, links: Boolean = true, parse: (String) -> List<MarkdownBlock>? = { parseMarkdown(it) }) {
    val blocks = remember(text) { parse(text) }
    val normal = if (quote) Tc.mono.copy(color = Tc.dim) else Tc.mono
    if (blocks == null) {
        Text(if (quote) text.lineSequence().first() else text, style = normal)
        return
    }
    val context = LocalContext.current
    val dim = Tc.dim
    val accent = Tc.lime
    val surface = Tc.surface
    val addressSize = Tc.small.fontSize
    Column {
        (if (quote) blocks.take(1) else blocks).forEach { block ->
            if (block is MarkdownBlock.Code) {
                val code = if (quote) block.text.lineSequence().first() else block.text
                val green = Tc.slots.getOrNull(12) ?: accent
                val red = Tc.danger
                Text(
                    buildAnnotatedString {
                        append(code)
                        var start = 0
                        block.lines?.forEach { kind ->
                            if (start >= code.length) return@buildAnnotatedString
                            val end = code.indexOf('\n', start).takeIf { it >= 0 } ?: code.length
                            val color = when (kind) {
                                DiffLine.ADDED -> green
                                DiffLine.REMOVED -> red
                                DiffLine.HEADER -> dim
                                DiffLine.HUNK -> accent
                                DiffLine.CONTEXT -> normal.color
                            }
                            if (end > start) addStyle(SpanStyle(color = color), start, end)
                            start = end + 1
                        }
                    },
                    style = normal.copy(fontFamily = Tc.code.fontFamily),
                    softWrap = false,
                    modifier = Modifier.background(surface, corner).horizontalScroll(rememberScrollState()).padding(4.dp),
                )
            } else {
                val (prefix, spans) = when (block) {
                    is MarkdownBlock.Line -> "" to block.spans
                    is MarkdownBlock.Quote -> "│ " to block.spans
                    is MarkdownBlock.Bullet -> "• " to block.spans
                    is MarkdownBlock.Numbered -> "${block.number}. " to block.spans
                    is MarkdownBlock.Code -> error("code blocks handled above")
                }
                val inline = mutableMapOf<String, InlineTextContent>()
                val annotated = buildAnnotatedString {
                    withStyle(SpanStyle(color = dim)) { append(prefix) }
                    spans.forEachIndexed { n, span ->
                        when (span) {
                            is MarkdownSpan.Emoji -> {
                                if (span.rows.isNotEmpty()) {
                                    val id = "emoji$n"
                                    appendInlineContent(id, span.reference)
                                    val w = (span.rows.firstOrNull()?.length ?: 1) * 1.5f
                                    val h = span.rows.size.coerceAtLeast(1) * 1.5f
                                    inline[id] = InlineTextContent(
                                        Placeholder(w.sp, h.sp, PlaceholderVerticalAlign.TextCenter),
                                    ) {
                                        EmojiGrid(span.rows, Modifier.fillMaxSize())
                                    }
                                } else {
                                    append(span.reference)
                                }
                            }
                            is MarkdownSpan.Plain -> append(span.text)
                            is MarkdownSpan.Bold -> withStyle(SpanStyle(fontWeight = FontWeight.Bold)) { append(span.text) }
                            is MarkdownSpan.Italic -> withStyle(SpanStyle(fontStyle = FontStyle.Italic)) { append(span.text) }
                            is MarkdownSpan.Strike -> withStyle(SpanStyle(textDecoration = TextDecoration.LineThrough)) { append(span.text) }
                            is MarkdownSpan.Code -> withStyle(SpanStyle(background = surface)) { append(span.text) }
                            is MarkdownSpan.Link -> {
                                val content = {
                                    withStyle(SpanStyle(color = accent, textDecoration = TextDecoration.Underline)) { append(span.label) }
                                    withStyle(SpanStyle(color = dim, fontSize = addressSize)) { append(" <${span.address}>") }
                                }
                                if (links) withLink(LinkAnnotation.Clickable(
                                    tag = span.address,
                                    styles = TextLinkStyles(focusedStyle = SpanStyle(background = surface)),
                                    linkInteractionListener = {
                                        copySensitive(context, span.address)
                                        Toast.makeText(context, "Address copied", Toast.LENGTH_SHORT).show()
                                    },
                                )) { content() } else content()
                            }
                        }
                    }
                    if (length == 0) append(" ")
                }
                Text(annotated, style = normal, inlineContent = inline)
            }
        }
    }
}
